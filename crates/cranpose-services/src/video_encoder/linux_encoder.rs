//! Linux low-latency H.264 encoder loading `libavcodec` + `libavutil` dynamically at runtime.
#![expect(
    unsafe_code,
    reason = "dynamically loads libavcodec and libavutil symbols through libc::dlopen and C FFI"
)]

use std::{
    collections::VecDeque,
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    mem::offset_of,
    ptr, slice,
    sync::OnceLock,
    time::Duration,
};

use super::{
    EncodeFrame, EncodedUnit, EncoderConfig, EncoderError, KeyframeRequest,
    config::{frame_as_nv12, validate_config},
};
use crate::VideoCodec;

const AV_PIX_FMT_NONE: c_int = -1;
const AV_NOPTS_VALUE: i64 = i64::MIN;
const AV_OPT_SEARCH_CHILDREN: c_int = 1;
const AV_PICTURE_TYPE_NONE: c_int = 0;
const AV_PICTURE_TYPE_I: c_int = 1;
const AV_PKT_FLAG_KEY: c_int = 0x0001;
const AVERROR_EAGAIN: c_int = -libc::EAGAIN;

#[repr(C)]
#[derive(Clone, Copy)]
struct AvRational {
    num: c_int,
    den: c_int,
}

#[repr(C)]
struct AvPacketHead {
    buf: *mut c_void,
    pts: i64,
    dts: i64,
    data: *mut u8,
    size: c_int,
    stream_index: c_int,
    flags: c_int,
}

#[repr(C)]
struct AvFrameHead {
    data: [*mut u8; 8],
    linesize: [c_int; 8],
    extended_data: *mut *mut u8,
    width: c_int,
    height: c_int,
    nb_samples: c_int,
    format: c_int,
}

struct AvApi {
    _libavutil: *mut c_void,
    _libavcodec: *mut c_void,
    av_frame_alloc: unsafe extern "C" fn() -> *mut c_void,
    av_frame_free: unsafe extern "C" fn(*mut *mut c_void),
    av_frame_get_buffer: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    av_frame_make_writable: unsafe extern "C" fn(*mut c_void) -> c_int,
    av_opt_set: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, c_int) -> c_int,
    av_opt_set_int: unsafe extern "C" fn(*mut c_void, *const c_char, i64, c_int) -> c_int,
    av_opt_set_image_size:
        unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int, c_int) -> c_int,
    av_opt_set_pixel_fmt: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int) -> c_int,
    av_opt_set_q: unsafe extern "C" fn(*mut c_void, *const c_char, AvRational, c_int) -> c_int,
    avcodec_find_encoder_by_name: unsafe extern "C" fn(*const c_char) -> *const c_void,
    avcodec_alloc_context3: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    avcodec_free_context: unsafe extern "C" fn(*mut *mut c_void),
    avcodec_open2: unsafe extern "C" fn(*mut c_void, *const c_void, *mut *mut c_void) -> c_int,
    avcodec_send_frame: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    avcodec_receive_packet: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    av_packet_alloc: unsafe extern "C" fn() -> *mut c_void,
    av_packet_free: unsafe extern "C" fn(*mut *mut c_void),
    av_packet_unref: unsafe extern "C" fn(*mut c_void),
    pix_fmt_yuv420p: c_int,
    frame_pict_type_offset: usize,
    frame_pts_offset: usize,
}

// SAFETY: loaded function pointers and shared library handles are process-global and immutable.
unsafe impl Send for AvApi {}
// SAFETY: same as Send.
unsafe impl Sync for AvApi {}

static AV_API: OnceLock<Option<AvApi>> = OnceLock::new();

fn av_api() -> Option<&'static AvApi> {
    AV_API.get_or_init(load_av_api).as_ref()
}

unsafe fn open_lib(name: &CStr) -> Option<*mut c_void> {
    // SAFETY: `name` is a static NUL-terminated library name.
    let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    (!handle.is_null()).then_some(handle)
}

unsafe fn load_sym<T: Copy>(lib: *mut c_void, name: &CStr) -> Option<T> {
    // SAFETY: `lib` is a valid dlopen handle and `name` is NUL-terminated.
    let sym = unsafe { libc::dlsym(lib, name.as_ptr()) };
    if sym.is_null() {
        return None;
    }
    // SAFETY: POSIX guarantees function pointer addresses convert cleanly via `dlsym`.
    Some(unsafe { std::mem::transmute_copy(&sym) })
}

fn load_av_api() -> Option<AvApi> {
    const PAIRS: [(&CStr, &CStr); 7] = [
        (c"libavcodec.so.63", c"libavutil.so.61"),
        (c"libavcodec.so.62", c"libavutil.so.60"),
        (c"libavcodec.so.61", c"libavutil.so.59"),
        (c"libavcodec.so.60", c"libavutil.so.58"),
        (c"libavcodec.so.59", c"libavutil.so.57"),
        (c"libavcodec.so.58", c"libavutil.so.56"),
        (c"libavcodec.so", c"libavutil.so"),
    ];
    for (codec_so, util_so) in PAIRS {
        // SAFETY: loads matching libavutil/libavcodec ABI pairs.
        let (codec_lib, util_lib) = unsafe {
            let Some(u) = open_lib(util_so) else {
                continue;
            };
            let Some(c) = open_lib(codec_so) else {
                libc::dlclose(u);
                continue;
            };
            (c, u)
        };
        if let Some(api) = load_symbols(codec_lib, util_lib) {
            return Some(api);
        }
        // SAFETY: releases handles when required symbols are absent.
        unsafe {
            libc::dlclose(codec_lib);
            libc::dlclose(util_lib);
        }
    }
    None
}

struct UtilSyms {
    avutil_version: unsafe extern "C" fn() -> c_uint,
    av_frame_alloc: unsafe extern "C" fn() -> *mut c_void,
    av_frame_free: unsafe extern "C" fn(*mut *mut c_void),
    av_frame_get_buffer: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    av_frame_make_writable: unsafe extern "C" fn(*mut c_void) -> c_int,
    av_get_pix_fmt: unsafe extern "C" fn(*const c_char) -> c_int,
    av_opt_set: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, c_int) -> c_int,
    av_opt_set_int: unsafe extern "C" fn(*mut c_void, *const c_char, i64, c_int) -> c_int,
    av_opt_set_image_size:
        unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int, c_int) -> c_int,
    av_opt_set_pixel_fmt: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int) -> c_int,
    av_opt_set_q: unsafe extern "C" fn(*mut c_void, *const c_char, AvRational, c_int) -> c_int,
}

struct CodecSyms {
    avcodec_find_encoder_by_name: unsafe extern "C" fn(*const c_char) -> *const c_void,
    avcodec_alloc_context3: unsafe extern "C" fn(*const c_void) -> *mut c_void,
    avcodec_free_context: unsafe extern "C" fn(*mut *mut c_void),
    avcodec_open2: unsafe extern "C" fn(*mut c_void, *const c_void, *mut *mut c_void) -> c_int,
    avcodec_send_frame: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    avcodec_receive_packet: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    av_packet_alloc: unsafe extern "C" fn() -> *mut c_void,
    av_packet_free: unsafe extern "C" fn(*mut *mut c_void),
    av_packet_unref: unsafe extern "C" fn(*mut c_void),
}

unsafe fn load_util_syms(util_lib: *mut c_void) -> Option<UtilSyms> {
    // SAFETY: symbols match documented FFmpeg libavutil C signatures.
    unsafe {
        Some(UtilSyms {
            avutil_version: load_sym(util_lib, c"avutil_version")?,
            av_frame_alloc: load_sym(util_lib, c"av_frame_alloc")?,
            av_frame_free: load_sym(util_lib, c"av_frame_free")?,
            av_frame_get_buffer: load_sym(util_lib, c"av_frame_get_buffer")?,
            av_frame_make_writable: load_sym(util_lib, c"av_frame_make_writable")?,
            av_get_pix_fmt: load_sym(util_lib, c"av_get_pix_fmt")?,
            av_opt_set: load_sym(util_lib, c"av_opt_set")?,
            av_opt_set_int: load_sym(util_lib, c"av_opt_set_int")?,
            av_opt_set_image_size: load_sym(util_lib, c"av_opt_set_image_size")?,
            av_opt_set_pixel_fmt: load_sym(util_lib, c"av_opt_set_pixel_fmt")?,
            av_opt_set_q: load_sym(util_lib, c"av_opt_set_q")?,
        })
    }
}

unsafe fn load_codec_syms(codec_lib: *mut c_void) -> Option<CodecSyms> {
    // SAFETY: symbols match documented FFmpeg libavcodec C signatures.
    unsafe {
        Some(CodecSyms {
            avcodec_find_encoder_by_name: load_sym(codec_lib, c"avcodec_find_encoder_by_name")?,
            avcodec_alloc_context3: load_sym(codec_lib, c"avcodec_alloc_context3")?,
            avcodec_free_context: load_sym(codec_lib, c"avcodec_free_context")?,
            avcodec_open2: load_sym(codec_lib, c"avcodec_open2")?,
            avcodec_send_frame: load_sym(codec_lib, c"avcodec_send_frame")?,
            avcodec_receive_packet: load_sym(codec_lib, c"avcodec_receive_packet")?,
            av_packet_alloc: load_sym(codec_lib, c"av_packet_alloc")?,
            av_packet_free: load_sym(codec_lib, c"av_packet_free")?,
            av_packet_unref: load_sym(codec_lib, c"av_packet_unref")?,
        })
    }
}

fn load_symbols(codec_lib: *mut c_void, util_lib: *mut c_void) -> Option<AvApi> {
    // SAFETY: `codec_lib` and `util_lib` are valid dlopen handles.
    unsafe {
        let u = load_util_syms(util_lib)?;
        let c = load_codec_syms(codec_lib)?;
        let pix_fmt_yuv420p = (u.av_get_pix_fmt)(c"yuv420p".as_ptr());
        if pix_fmt_yuv420p == AV_PIX_FMT_NONE {
            return None;
        }
        let mut tmp_frame = (u.av_frame_alloc)();
        if tmp_frame.is_null() {
            return None;
        }
        let qwords = slice::from_raw_parts(tmp_frame.cast::<i64>(), 40);
        let frame_pts_offset = (15..qwords.len())
            .find(|&idx| qwords[idx] == AV_NOPTS_VALUE)
            .map(|idx| idx * size_of::<i64>());
        (u.av_frame_free)(&mut tmp_frame);

        Some(AvApi {
            _libavutil: util_lib,
            _libavcodec: codec_lib,
            av_frame_alloc: u.av_frame_alloc,
            av_frame_free: u.av_frame_free,
            av_frame_get_buffer: u.av_frame_get_buffer,
            av_frame_make_writable: u.av_frame_make_writable,
            av_opt_set: u.av_opt_set,
            av_opt_set_int: u.av_opt_set_int,
            av_opt_set_image_size: u.av_opt_set_image_size,
            av_opt_set_pixel_fmt: u.av_opt_set_pixel_fmt,
            av_opt_set_q: u.av_opt_set_q,
            avcodec_find_encoder_by_name: c.avcodec_find_encoder_by_name,
            avcodec_alloc_context3: c.avcodec_alloc_context3,
            avcodec_free_context: c.avcodec_free_context,
            avcodec_open2: c.avcodec_open2,
            avcodec_send_frame: c.avcodec_send_frame,
            avcodec_receive_packet: c.avcodec_receive_packet,
            av_packet_alloc: c.av_packet_alloc,
            av_packet_free: c.av_packet_free,
            av_packet_unref: c.av_packet_unref,
            pix_fmt_yuv420p,
            frame_pict_type_offset: pict_type_offset((u.avutil_version)()),
            frame_pts_offset: frame_pts_offset?,
        })
    }
}

// `AVFrame::key_frame` stands between `format` and `pict_type` up to FFmpeg 7 (libavutil 59).
fn pict_type_offset(avutil_version: c_uint) -> usize {
    let after_format = offset_of!(AvFrameHead, format) + size_of::<c_int>();
    if avutil_version >> 16 < 60 {
        after_format + size_of::<c_int>()
    } else {
        after_format
    }
}

const CANDIDATE_ENCODERS: [&CStr; 3] = [c"libx264", c"libopenh264", c"h264_nvenc"];

pub(super) struct Backend {
    av: &'static AvApi,
    lavc: Lavc,
    config: EncoderConfig,
    nv12_scratch: Vec<u8>,
    // The encoder counts time in frames, so that its rate control divides the bit rate among
    // them. The timestamps of the frames it still holds wait here, the oldest first.
    next_frame: i64,
    pending: VecDeque<(i64, Duration)>,
}

impl Backend {
    pub(super) fn new(config: EncoderConfig) -> Result<Self, EncoderError> {
        validate_config(&config)?;
        let av = av_api().ok_or(EncoderError::Unavailable)?;
        let lavc = Lavc::open(av, config)?;
        Ok(Self {
            av,
            lavc,
            config,
            nv12_scratch: Vec::new(),
            next_frame: 0,
            pending: VecDeque::new(),
        })
    }

    pub(super) fn is_available(codec: VideoCodec) -> bool {
        if codec != VideoCodec::H264 {
            return false;
        }
        let Some(av) = av_api() else {
            return false;
        };
        CANDIDATE_ENCODERS.iter().any(|name| {
            // SAFETY: `name` is a static NUL-terminated encoder name.
            !unsafe { (av.avcodec_find_encoder_by_name)(name.as_ptr()) }.is_null()
        })
    }

    pub(super) fn encode(
        &mut self,
        frame: EncodeFrame<'_>,
    ) -> Result<Vec<EncodedUnit>, EncoderError> {
        let nv12 = frame_as_nv12(&self.config, &frame, &mut self.nv12_scratch)?;
        let width = self.config.width as usize;
        let height = self.config.height as usize;

        // SAFETY: `frame` is a valid allocated AVFrame owned by `Backend`.
        if unsafe { (self.av.av_frame_make_writable)(self.lavc.frame) } < 0 {
            return Err(EncoderError::Failed("av_frame_make_writable failed".into()));
        }
        // SAFETY: `AvFrameHead` matches FFmpeg's ABI-stable AVFrame prefix.
        let head = unsafe { &mut *self.lavc.frame.cast::<AvFrameHead>() };
        let y_len = width * height;
        let half_w = width / 2;
        let half_h = height / 2;
        let y_stride = usize::try_from(head.linesize[0]).unwrap_or(0);
        let u_stride = usize::try_from(head.linesize[1]).unwrap_or(0);
        let v_stride = usize::try_from(head.linesize[2]).unwrap_or(0);
        if y_stride < width || u_stride < half_w || v_stride < half_w {
            return Err(EncoderError::Failed("invalid AVFrame plane strides".into()));
        }
        for y in 0..height {
            // SAFETY: plane 0 has `height` rows of at least `y_stride >= width` bytes.
            let dst = unsafe { slice::from_raw_parts_mut(head.data[0].add(y * y_stride), width) };
            dst.copy_from_slice(&nv12[y * width..(y + 1) * width]);
        }
        for cy in 0..half_h {
            // SAFETY: planes 1 and 2 have `half_h` rows of `u_stride`/`v_stride >= half_w` bytes.
            let u_dst =
                unsafe { slice::from_raw_parts_mut(head.data[1].add(cy * u_stride), half_w) };
            let v_dst =
                unsafe { slice::from_raw_parts_mut(head.data[2].add(cy * v_stride), half_w) };
            let uv_row = &nv12[y_len + cy * width..y_len + (cy + 1) * width];
            for cx in 0..half_w {
                u_dst[cx] = uv_row[cx * 2];
                v_dst[cx] = uv_row[cx * 2 + 1];
            }
        }

        let pict_type = match frame.keyframe {
            KeyframeRequest::Force => AV_PICTURE_TYPE_I,
            KeyframeRequest::Auto => AV_PICTURE_TYPE_NONE,
        };
        // SAFETY: both offsets were taken from the AVFrame of the same libavutil.
        unsafe {
            let bytes = self.lavc.frame.cast::<u8>();
            ptr::write(
                bytes.add(self.av.frame_pict_type_offset).cast::<c_int>(),
                pict_type,
            );
            ptr::write(
                bytes.add(self.av.frame_pts_offset).cast::<i64>(),
                self.next_frame,
            );
        }

        // SAFETY: both are valid FFmpeg objects.
        let sent = unsafe { (self.av.avcodec_send_frame)(self.lavc.ctx, self.lavc.frame) };
        if sent < 0 {
            return Err(EncoderError::Failed(format!(
                "avcodec_send_frame failed: {sent}"
            )));
        }
        self.pending.push_back((self.next_frame, frame.timestamp));
        self.next_frame += 1;
        self.receive_units()
    }

    fn receive_units(&mut self) -> Result<Vec<EncodedUnit>, EncoderError> {
        let mut units = Vec::new();
        loop {
            // SAFETY: both are valid FFmpeg objects.
            let rc = unsafe { (self.av.avcodec_receive_packet)(self.lavc.ctx, self.lavc.pkt) };
            if rc == AVERROR_EAGAIN {
                return Ok(units);
            }
            if rc < 0 {
                return Err(EncoderError::Failed(format!(
                    "avcodec_receive_packet failed: {rc}"
                )));
            }
            // SAFETY: `AvPacketHead` matches FFmpeg's ABI-stable AVPacket prefix.
            let pkt_head = unsafe { &*self.lavc.pkt.cast::<AvPacketHead>() };
            if !pkt_head.data.is_null() && pkt_head.size > 0 {
                let len = usize::try_from(pkt_head.size).unwrap_or(0);
                // SAFETY: `pkt_head.data` holds `len` bytes until `av_packet_unref`.
                let bytes = unsafe { slice::from_raw_parts(pkt_head.data, len) }.to_vec();
                let unit = EncodedUnit {
                    data: bytes,
                    timestamp: take_timestamp(&mut self.pending, pkt_head.pts),
                    is_keyframe: (pkt_head.flags & AV_PKT_FLAG_KEY) != 0,
                };
                units.push(unit.with_named_colors());
            }
            // SAFETY: releases packet buffer reference before the next receive call.
            unsafe { (self.av.av_packet_unref)(self.lavc.pkt) };
        }
    }

    pub(super) fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<(), EncoderError> {
        let bps = bitrate_bps.max(32_000);
        if bps == self.config.bitrate_bps {
            return Ok(());
        }
        let config = EncoderConfig {
            bitrate_bps: bps,
            ..self.config
        };
        if self.lavc.takes_new_bitrate {
            set_rate(self.av, self.lavc.ctx, bps)?;
        } else {
            self.lavc = Lavc::open(self.av, config)?;
            self.pending.clear();
        }
        self.config = config;
        Ok(())
    }
}

// Removes the frames up to number `frame` from `pending` and returns the timestamp of the last.
fn take_timestamp(pending: &mut VecDeque<(i64, Duration)>, frame: i64) -> Duration {
    let mut timestamp = Duration::ZERO;
    while let Some(&(number, stamp)) = pending.front()
        && number <= frame
    {
        timestamp = stamp;
        pending.pop_front();
    }
    timestamp
}

fn option_result(key: &CStr, rc: c_int) -> Result<(), EncoderError> {
    if rc < 0 {
        return Err(EncoderError::Configure(format!(
            "libavcodec refused the option {}: {rc}",
            key.to_string_lossy()
        )));
    }
    Ok(())
}

// libx264 changes its rate on a live stream only when it has a rate buffer. One second of the bit
// rate holds a keyframe.
fn set_rate(av: &'static AvApi, ctx: *mut c_void, bitrate_bps: u32) -> Result<(), EncoderError> {
    for key in [c"b", c"maxrate", c"bufsize"] {
        // SAFETY: sets an AVOption of `AVCodecContext` on a valid context.
        let rc = unsafe { (av.av_opt_set_int)(ctx, key.as_ptr(), i64::from(bitrate_bps), 0) };
        option_result(key, rc)?;
    }
    Ok(())
}

fn configure_lavc_options(
    av: &'static AvApi,
    ctx: *mut c_void,
    config: EncoderConfig,
    name: &CStr,
) -> Result<(), EncoderError> {
    let frame_time = AvRational {
        num: 1,
        den: i32::try_from(config.fps).unwrap_or(30),
    };
    // SAFETY: sets AVOption keys of `AVCodecContext` on a valid allocated context.
    unsafe {
        let width = i32::try_from(config.width).unwrap_or(640);
        let height = i32::try_from(config.height).unwrap_or(480);
        let size = c"video_size";
        let rc = (av.av_opt_set_image_size)(ctx, size.as_ptr(), width, height, 0);
        option_result(size, rc)?;
        let format = c"pixel_format";
        let rc = (av.av_opt_set_pixel_fmt)(ctx, format.as_ptr(), av.pix_fmt_yuv420p, 0);
        option_result(format, rc)?;
        let time_base = c"time_base";
        let rc = (av.av_opt_set_q)(ctx, time_base.as_ptr(), frame_time, 0);
        option_result(time_base, rc)?;
    }
    for (key, value) in [
        (c"g", i64::from(config.keyframe_interval.max(1))),
        (c"bf", 0),
    ] {
        // SAFETY: as above.
        let rc = unsafe { (av.av_opt_set_int)(ctx, key.as_ptr(), value, 0) };
        option_result(key, rc)?;
    }
    set_rate(av, ctx, config.bitrate_bps)?;
    let codec_opts: &[(&CStr, &CStr)] = if name == c"libx264" {
        &[
            (c"preset", c"ultrafast"),
            (c"tune", c"zerolatency"),
            (c"profile", c"baseline"),
            (c"x264-params", c"repeat-headers=1:annexb=1:bframes=0"),
        ]
    } else if name == c"h264_nvenc" {
        &[
            (c"preset", c"p1"),
            (c"tune", c"ull"),
            (c"profile", c"baseline"),
        ]
    } else {
        // OpenH264 holds its bit rate only when it may leave out a frame.
        &[(c"allow_skip_frames", c"1")]
    };
    for &(key, value) in codec_opts {
        // SAFETY: as above, with the encoder's own options.
        let rc =
            unsafe { (av.av_opt_set)(ctx, key.as_ptr(), value.as_ptr(), AV_OPT_SEARCH_CHILDREN) };
        // Presets differ between releases of an encoder, which opens without them too.
        if let Err(error) = option_result(key, rc) {
            log::debug!("video encoder: {error}");
        }
    }
    Ok(())
}

// An open encoder with the frame it reads and the packet it fills. A null pointer is one that
// FFmpeg did not give.
struct Lavc {
    av: &'static AvApi,
    ctx: *mut c_void,
    frame: *mut c_void,
    pkt: *mut c_void,
    takes_new_bitrate: bool,
}

// SAFETY: the three FFmpeg objects are owned by `Lavc` and used through `&mut Backend`.
unsafe impl Send for Lavc {}

impl Drop for Lavc {
    fn drop(&mut self) {
        // SAFETY: releases the FFmpeg objects in teardown order. Each call accepts null.
        unsafe {
            (self.av.av_packet_free)(&mut self.pkt);
            (self.av.av_frame_free)(&mut self.frame);
            (self.av.avcodec_free_context)(&mut self.ctx);
        }
    }
}

impl Lavc {
    fn open(av: &'static AvApi, config: EncoderConfig) -> Result<Self, EncoderError> {
        let mut last_err = EncoderError::Unavailable;
        for name in CANDIDATE_ENCODERS {
            // SAFETY: probes encoder by static NUL-terminated name.
            let codec = unsafe { (av.avcodec_find_encoder_by_name)(name.as_ptr()) };
            if codec.is_null() {
                continue;
            }
            match Self::open_encoder(av, codec, config, name) {
                Ok(lavc) => return Ok(lavc),
                Err(err) => last_err = err,
            }
        }
        Err(last_err)
    }

    fn open_encoder(
        av: &'static AvApi,
        codec: *const c_void,
        config: EncoderConfig,
        name: &CStr,
    ) -> Result<Self, EncoderError> {
        // SAFETY: allocates the context of a found encoder, an input frame and an output packet.
        let lavc = unsafe {
            Self {
                av,
                ctx: (av.avcodec_alloc_context3)(codec),
                frame: (av.av_frame_alloc)(),
                pkt: (av.av_packet_alloc)(),
                // OpenH264 reads its rate when it opens.
                takes_new_bitrate: name != c"libopenh264",
            }
        };
        if lavc.ctx.is_null() || lavc.frame.is_null() || lavc.pkt.is_null() {
            return Err(EncoderError::Failed(
                "failed to allocate AVCodecContext, AVFrame or AVPacket".into(),
            ));
        }
        configure_lavc_options(av, lavc.ctx, config, name)?;
        // SAFETY: opens the configured encoder context.
        let opened = unsafe { (av.avcodec_open2)(lavc.ctx, codec, ptr::null_mut()) };
        if opened < 0 {
            return Err(EncoderError::Configure(format!(
                "{} open failed: {opened}",
                name.to_string_lossy()
            )));
        }
        // SAFETY: configures frame geometry before allocating buffers.
        let allocated = unsafe {
            let head = &mut *lavc.frame.cast::<AvFrameHead>();
            head.width = i32::try_from(config.width).unwrap_or(640);
            head.height = i32::try_from(config.height).unwrap_or(480);
            head.format = av.pix_fmt_yuv420p;
            (av.av_frame_get_buffer)(lavc.frame, 32)
        };
        if allocated < 0 {
            return Err(EncoderError::Failed(format!(
                "av_frame_get_buffer failed: {allocated}"
            )));
        }
        Ok(lavc)
    }
}
