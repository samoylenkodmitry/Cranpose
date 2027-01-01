//! Android `AMediaCodec` low-latency hardware H.264 encoder.
#![expect(
    unsafe_code,
    reason = "AMediaCodec is an Android NDK C API accessed through ndk_sys with dynamic parameter lookup"
)]

use std::{
    ffi::{CStr, c_void},
    ptr::{self, NonNull},
    slice,
    sync::OnceLock,
    time::Duration,
};

use ndk::media::media_format::MediaFormat;
use ndk_sys::{
    AMediaCodec, AMediaCodec_configure, AMediaCodec_createEncoderByType, AMediaCodec_delete,
    AMediaCodec_dequeueInputBuffer, AMediaCodec_dequeueOutputBuffer, AMediaCodec_getInputBuffer,
    AMediaCodec_getOutputBuffer, AMediaCodec_queueInputBuffer, AMediaCodec_releaseOutputBuffer,
    AMediaCodec_start, AMediaCodec_stop, AMediaCodecBufferInfo, AMediaFormat, media_status_t,
};

use super::{
    EncodeFrame, EncodedUnit, EncoderConfig, EncoderError, KeyframeRequest,
    config::{frame_as_nv12, has_h264_sps, validate_config},
};
use crate::VideoCodec;

const H264_MIME: &str = "video/avc";
const H264_MIME_C: &CStr = c"video/avc";
const CONFIGURE_FLAG_ENCODE: u32 = 1;
const BUFFER_FLAG_KEY_FRAME: u32 = 1;
const BUFFER_FLAG_CODEC_CONFIG: u32 = 2;
const INPUT_TIMEOUT_US: i64 = 12_000;
const INPUT_ATTEMPTS: usize = 8;
const OUTPUT_FIRST_TIMEOUT_US: i64 = 8_000;
const INFO_TRY_AGAIN_LATER: isize = -1;
const INFO_OUTPUT_FORMAT_CHANGED: isize = -2;
const INFO_OUTPUT_BUFFERS_CHANGED: isize = -3;

type SetParametersFn =
    unsafe extern "C" fn(*mut AMediaCodec, *const AMediaFormat) -> media_status_t;
type GetInputFormatFn = unsafe extern "C" fn(*mut AMediaCodec) -> *mut AMediaFormat;

// Resolves a function that is newer than Android 7, against which an app links.
fn newer_fn(name: &CStr) -> Option<NonNull<c_void>> {
    // SAFETY: opens the library that this module links to and looks up one name.
    unsafe {
        let lib = libc::dlopen(c"libmediandk.so".as_ptr(), libc::RTLD_LAZY);
        if lib.is_null() {
            return None;
        }
        NonNull::new(libc::dlsym(lib, name.as_ptr()))
    }
}

fn set_parameters_fn() -> Option<SetParametersFn> {
    static FN: OnceLock<Option<SetParametersFn>> = OnceLock::new();
    *FN.get_or_init(|| {
        newer_fn(c"AMediaCodec_setParameters").map(|symbol| {
            // SAFETY: the NDK declares this signature for `AMediaCodec_setParameters`.
            unsafe { std::mem::transmute::<*mut c_void, SetParametersFn>(symbol.as_ptr()) }
        })
    })
}

fn get_input_format_fn() -> Option<GetInputFormatFn> {
    static FN: OnceLock<Option<GetInputFormatFn>> = OnceLock::new();
    *FN.get_or_init(|| {
        newer_fn(c"AMediaCodec_getInputFormat").map(|symbol| {
            // SAFETY: the NDK declares this signature for `AMediaCodec_getInputFormat`.
            unsafe { std::mem::transmute::<*mut c_void, GetInputFormatFn>(symbol.as_ptr()) }
        })
    })
}

// How an input buffer holds the chroma samples, with MediaCodec's number of the colour format.
#[derive(Clone, Copy)]
enum ChromaPlanes {
    Interleaved = 21,
    Separate = 19,
}

// Where a codec wants the rows of an NV12 frame in its input buffer.
#[derive(Clone, Copy)]
struct InputLayout {
    width: usize,
    height: usize,
    stride: usize,
    luma_rows: usize,
    chroma: ChromaPlanes,
}

impl InputLayout {
    fn of(codec: NonNull<AMediaCodec>, config: EncoderConfig, chroma: ChromaPlanes) -> Self {
        let (width, height) = (config.width as usize, config.height as usize);
        let packed = Self {
            width,
            height,
            stride: width,
            luma_rows: height,
            chroma,
        };
        let Some(get_input_format) = get_input_format_fn() else {
            return packed;
        };
        // SAFETY: `codec` is a started codec, and the returned format is owned by the caller.
        let format = unsafe {
            let Some(raw) = NonNull::new(get_input_format(codec.as_ptr())) else {
                return packed;
            };
            MediaFormat::from_ptr(raw)
        };
        let at_least = |key: &str, least: usize| {
            format
                .i32(key)
                .and_then(|value| usize::try_from(value).ok())
                .map_or(least, |value| value.max(least))
        };
        Self {
            stride: at_least("stride", width),
            luma_rows: at_least("slice-height", height),
            ..packed
        }
    }

    fn byte_len(self) -> usize {
        let chroma_rows = match self.chroma {
            ChromaPlanes::Interleaved => self.height / 2,
            ChromaPlanes::Separate => self.luma_rows / 2,
        };
        self.stride * (self.luma_rows + chroma_rows)
    }

    fn write(self, nv12: &[u8], out: &mut [u8]) {
        let (luma, chroma) = nv12.split_at(self.width * self.height);
        let (luma_out, chroma_out) = out.split_at_mut(self.stride * self.luma_rows);
        copy_rows(luma, self.width, luma_out, self.stride);
        match self.chroma {
            ChromaPlanes::Interleaved => copy_rows(chroma, self.width, chroma_out, self.stride),
            ChromaPlanes::Separate => {
                let stride = self.stride / 2;
                let (u_out, v_out) = chroma_out.split_at_mut(stride * (self.luma_rows / 2));
                for ((row, u_row), v_row) in chroma
                    .chunks_exact(self.width)
                    .zip(u_out.chunks_mut(stride))
                    .zip(v_out.chunks_mut(stride))
                {
                    for ((pair, u), v) in row.as_chunks::<2>().0.iter().zip(u_row).zip(v_row) {
                        [*u, *v] = *pair;
                    }
                }
            }
        }
    }
}

fn copy_rows(from: &[u8], width: usize, to: &mut [u8], stride: usize) {
    for (row, row_out) in from.chunks_exact(width).zip(to.chunks_mut(stride)) {
        row_out[..width].copy_from_slice(row);
    }
}

// A started encoder. It holds the parameter sets, which some codecs send only once.
struct Codec {
    raw: NonNull<AMediaCodec>,
    input: InputLayout,
    config_nals: Vec<u8>,
}

// SAFETY: `Codec` exclusively owns the `AMediaCodec` handle, which any one thread may call.
unsafe impl Send for Codec {}

impl Drop for Codec {
    fn drop(&mut self) {
        // SAFETY: stops and deletes the owned `AMediaCodec` handle exactly once.
        unsafe {
            let _ = AMediaCodec_stop(self.raw.as_ptr());
            let _ = AMediaCodec_delete(self.raw.as_ptr());
        }
    }
}

impl Codec {
    // Returns `false` when the codec has no free input buffer yet.
    fn submit(&mut self, nv12: &[u8], pts_us: u64) -> Result<bool, EncoderError> {
        // SAFETY: `raw` is started and owned by `self`.
        let input_idx =
            unsafe { AMediaCodec_dequeueInputBuffer(self.raw.as_ptr(), INPUT_TIMEOUT_US) };
        let Ok(idx) = usize::try_from(input_idx) else {
            return Ok(false);
        };
        let mut buf_size = 0usize;
        // SAFETY: retrieves the dequeued input buffer pointer and its capacity.
        let buf_ptr = unsafe { AMediaCodec_getInputBuffer(self.raw.as_ptr(), idx, &mut buf_size) };
        let len = self.input.byte_len();
        if buf_ptr.is_null() || buf_size < len {
            return Err(EncoderError::Failed(format!(
                "an input buffer of {buf_size} bytes takes no frame of {len}"
            )));
        }
        // SAFETY: `buf_ptr` is valid for `buf_size >= len` bytes until queued.
        self.input
            .write(nv12, unsafe { slice::from_raw_parts_mut(buf_ptr, len) });
        // SAFETY: queues the filled input buffer back to the codec.
        let status =
            unsafe { AMediaCodec_queueInputBuffer(self.raw.as_ptr(), idx, 0, len, pts_us, 0) };
        if status != media_status_t::AMEDIA_OK {
            return Err(EncoderError::Failed(format!(
                "AMediaCodec_queueInputBuffer failed: {status:?}"
            )));
        }
        Ok(true)
    }

    fn drain(&mut self, units: &mut Vec<EncodedUnit>) -> Result<(), EncoderError> {
        let mut timeout_us = OUTPUT_FIRST_TIMEOUT_US;
        for _ in 0..8 {
            let mut info = AMediaCodecBufferInfo {
                offset: 0,
                size: 0,
                presentationTimeUs: 0,
                flags: 0,
            };
            // SAFETY: dequeues an encoded output buffer if one is ready.
            let out_idx = unsafe {
                AMediaCodec_dequeueOutputBuffer(self.raw.as_ptr(), &mut info, timeout_us)
            };
            if out_idx >= 0 {
                timeout_us = 0;
                self.collect_output_buffer(out_idx as usize, info, units);
            } else if out_idx == INFO_OUTPUT_FORMAT_CHANGED
                || out_idx == INFO_OUTPUT_BUFFERS_CHANGED
            {
                timeout_us = 0;
            } else if out_idx == INFO_TRY_AGAIN_LATER {
                break;
            } else {
                return Err(EncoderError::Failed(format!(
                    "AMediaCodec_dequeueOutputBuffer failed: {out_idx}"
                )));
            }
        }
        Ok(())
    }

    fn collect_output_buffer(
        &mut self,
        idx: usize,
        info: AMediaCodecBufferInfo,
        units: &mut Vec<EncodedUnit>,
    ) {
        let mut out_cap = 0usize;
        // SAFETY: retrieves pointer to the dequeued output buffer.
        let out_ptr = unsafe { AMediaCodec_getOutputBuffer(self.raw.as_ptr(), idx, &mut out_cap) };
        if !out_ptr.is_null() && info.offset >= 0 && info.size > 0 {
            let start = info.offset as usize;
            let end = start.saturating_add(info.size as usize).min(out_cap);
            if start < end {
                // SAFETY: `[start..end]` lies within `out_cap` bytes of the dequeued buffer.
                let bytes = unsafe { slice::from_raw_parts(out_ptr.add(start), end - start) };
                self.handle_output_bytes(bytes, info, units);
            }
        }
        // SAFETY: releases the dequeued output buffer back to the codec.
        unsafe {
            let _ = AMediaCodec_releaseOutputBuffer(self.raw.as_ptr(), idx, false);
        }
    }

    fn handle_output_bytes(
        &mut self,
        bytes: &[u8],
        info: AMediaCodecBufferInfo,
        units: &mut Vec<EncodedUnit>,
    ) {
        if (info.flags & BUFFER_FLAG_CODEC_CONFIG) != 0 {
            self.config_nals.clear();
            self.config_nals.extend_from_slice(bytes);
            return;
        }
        let is_keyframe = (info.flags & BUFFER_FLAG_KEY_FRAME) != 0;
        let prepend_config = is_keyframe && !self.config_nals.is_empty() && !has_h264_sps(bytes);
        let mut data = Vec::with_capacity(
            bytes.len()
                + if prepend_config {
                    self.config_nals.len()
                } else {
                    0
                },
        );
        if prepend_config {
            data.extend_from_slice(&self.config_nals);
        }
        data.extend_from_slice(bytes);
        let out_pts = u64::try_from(info.presentationTimeUs.max(0)).unwrap_or(0);
        let unit = EncodedUnit {
            data,
            timestamp: Duration::from_micros(out_pts),
            is_keyframe,
        };
        units.push(unit.with_named_colors());
    }

    fn set_parameters(&self, params: &MediaFormat) -> Result<(), EncoderError> {
        let Some(set_params) = set_parameters_fn() else {
            return Err(EncoderError::Failed(
                "an encoder takes new parameters from Android 8 on".into(),
            ));
        };
        // SAFETY: `self.raw` and `params.as_ptr()` are valid NDK handles.
        let status = unsafe { set_params(self.raw.as_ptr(), params.as_ptr()) };
        if status == media_status_t::AMEDIA_OK {
            Ok(())
        } else {
            Err(EncoderError::Failed(format!(
                "AMediaCodec_setParameters failed: {status:?}"
            )))
        }
    }
}

pub(super) struct Backend {
    codec: Codec,
    config: EncoderConfig,
    nv12_scratch: Vec<u8>,
}

impl Backend {
    pub(super) fn new(config: EncoderConfig) -> Result<Self, EncoderError> {
        validate_config(&config)?;
        Ok(Self {
            codec: open_encoder(config)?,
            config,
            nv12_scratch: Vec::new(),
        })
    }

    pub(super) fn is_available(codec: VideoCodec) -> bool {
        if codec != VideoCodec::H264 {
            return false;
        }
        // SAFETY: probes availability of an Android H.264 encoder and deletes the probe handle immediately.
        unsafe {
            let raw = AMediaCodec_createEncoderByType(H264_MIME_C.as_ptr());
            if raw.is_null() {
                false
            } else {
                let _ = AMediaCodec_delete(raw);
                true
            }
        }
    }

    pub(super) fn encode(
        &mut self,
        frame: EncodeFrame<'_>,
    ) -> Result<Vec<EncodedUnit>, EncoderError> {
        let nv12 = frame_as_nv12(&self.config, &frame, &mut self.nv12_scratch)?;
        if matches!(frame.keyframe, KeyframeRequest::Force) {
            let mut params = MediaFormat::new();
            params.set_i32("request-sync", 0);
            if let Err(error) = self.codec.set_parameters(&params) {
                log::debug!("video encoder: no keyframe on request: {error}");
            }
        }
        let pts_us = u64::try_from(frame.timestamp.as_micros()).unwrap_or(u64::MAX);
        let mut units = Vec::new();
        // A codec whose output waits takes no input.
        for _ in 0..INPUT_ATTEMPTS {
            if self.codec.submit(nv12, pts_us)? {
                self.codec.drain(&mut units)?;
                return Ok(units);
            }
            self.codec.drain(&mut units)?;
        }
        Err(EncoderError::Failed(
            "the encoder gave no input buffer".into(),
        ))
    }

    pub(super) fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<(), EncoderError> {
        let bps = bitrate_bps.max(32_000);
        let mut params = MediaFormat::new();
        params.set_i32("video-bitrate", i32::try_from(bps).unwrap_or(i32::MAX));
        self.codec.set_parameters(&params)?;
        self.config.bitrate_bps = bps;
        Ok(())
    }
}

fn open_encoder(config: EncoderConfig) -> Result<Codec, EncoderError> {
    let mut last_error = String::new();
    let i_frame_secs =
        i32::try_from(config.keyframe_interval.div_ceil(config.fps.max(1)).max(1)).unwrap_or(2);
    for chroma in [ChromaPlanes::Interleaved, ChromaPlanes::Separate] {
        // SAFETY: creates a new H.264 encoder codec instance.
        let Some(codec) =
            NonNull::new(unsafe { AMediaCodec_createEncoderByType(H264_MIME_C.as_ptr()) })
        else {
            return Err(EncoderError::Unavailable);
        };
        let mut format = MediaFormat::new();
        format.set_str("mime", H264_MIME);
        format.set_i32("width", i32::try_from(config.width).unwrap_or(i32::MAX));
        format.set_i32("height", i32::try_from(config.height).unwrap_or(i32::MAX));
        format.set_i32("color-format", chroma as i32);
        format.set_i32(
            "bitrate",
            i32::try_from(config.bitrate_bps).unwrap_or(i32::MAX),
        );
        format.set_i32("frame-rate", i32::try_from(config.fps).unwrap_or(30));
        format.set_i32("i-frame-interval", i_frame_secs);
        format.set_i32("priority", 0);
        // SAFETY: configures and starts the newly created encoder codec.
        let status = unsafe {
            let cfg_res = AMediaCodec_configure(
                codec.as_ptr(),
                format.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                CONFIGURE_FLAG_ENCODE,
            );
            if cfg_res == media_status_t::AMEDIA_OK {
                AMediaCodec_start(codec.as_ptr())
            } else {
                cfg_res
            }
        };
        if status == media_status_t::AMEDIA_OK {
            return Ok(Codec {
                raw: codec,
                input: InputLayout::of(codec, config, chroma),
                config_nals: Vec::new(),
            });
        }
        last_error = format!("color format {}: {status:?}", chroma as i32);
        // SAFETY: deletes the unstarted encoder before retrying another color format.
        unsafe {
            let _ = AMediaCodec_delete(codec.as_ptr());
        }
    }
    Err(EncoderError::Configure(last_error))
}
