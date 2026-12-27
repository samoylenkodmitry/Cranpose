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
const COLOR_FORMAT_YUV420_SEMIPLANAR: i32 = 21;
const COLOR_FORMAT_YUV420_FLEXIBLE: i32 = 0x7F42_0888;
const CONFIGURE_FLAG_ENCODE: u32 = 1;
const BUFFER_FLAG_KEY_FRAME: u32 = 1;
const BUFFER_FLAG_CODEC_CONFIG: u32 = 2;
const INPUT_TIMEOUT_US: i64 = 12_000;
const OUTPUT_FIRST_TIMEOUT_US: i64 = 8_000;
const INFO_TRY_AGAIN_LATER: isize = -1;
const INFO_OUTPUT_FORMAT_CHANGED: isize = -2;
const INFO_OUTPUT_BUFFERS_CHANGED: isize = -3;

type SetParametersFn =
    unsafe extern "C" fn(*mut AMediaCodec, *const AMediaFormat) -> media_status_t;

fn set_parameters_fn() -> Option<SetParametersFn> {
    static FN: OnceLock<Option<SetParametersFn>> = OnceLock::new();
    *FN.get_or_init(|| {
        // SAFETY: resolves optional API 26+ `AMediaCodec_setParameters` symbol from `libmediandk.so`.
        unsafe {
            let lib = libc::dlopen(c"libmediandk.so".as_ptr(), libc::RTLD_LAZY);
            if lib.is_null() {
                return None;
            }
            let sym = libc::dlsym(lib, c"AMediaCodec_setParameters".as_ptr());
            if sym.is_null() {
                return None;
            }
            Some(std::mem::transmute::<*mut c_void, SetParametersFn>(sym))
        }
    })
}

pub(super) struct Backend {
    codec: NonNull<AMediaCodec>,
    config: EncoderConfig,
    codec_config_nals: Vec<u8>,
    nv12_scratch: Vec<u8>,
    force_next_keyframe: bool,
}

// SAFETY: `Backend` exclusively owns the `AMediaCodec` handle and all methods take `&mut self`.
unsafe impl Send for Backend {}

impl Backend {
    pub(super) fn new(config: EncoderConfig) -> Result<Self, EncoderError> {
        validate_config(&config)?;
        let codec = open_encoder(config)?;
        Ok(Self {
            codec,
            config,
            codec_config_nals: Vec::new(),
            nv12_scratch: Vec::new(),
            force_next_keyframe: true,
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
        if self.force_next_keyframe || matches!(frame.keyframe, KeyframeRequest::Force) {
            self.force_next_keyframe = false;
            let mut params = MediaFormat::new();
            params.set_i32("request-sync-frame", 0);
            self.apply_parameters(&params);
        }
        let nv12 = frame_as_nv12(&self.config, &frame, &mut self.nv12_scratch)?;
        let pts_us = u64::try_from(frame.timestamp.as_micros()).unwrap_or(u64::MAX);
        submit_nv12_input(self.codec, nv12, pts_us)?;
        self.drain_encoded_units()
    }

    fn drain_encoded_units(&mut self) -> Result<Vec<EncodedUnit>, EncoderError> {
        let mut units = Vec::new();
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
                AMediaCodec_dequeueOutputBuffer(self.codec.as_ptr(), &mut info, timeout_us)
            };
            if out_idx >= 0 {
                timeout_us = 0;
                self.collect_output_buffer(out_idx as usize, info, &mut units);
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
        Ok(units)
    }

    fn collect_output_buffer(
        &mut self,
        idx: usize,
        info: AMediaCodecBufferInfo,
        units: &mut Vec<EncodedUnit>,
    ) {
        let mut out_cap = 0usize;
        // SAFETY: retrieves pointer to the dequeued output buffer.
        let out_ptr =
            unsafe { AMediaCodec_getOutputBuffer(self.codec.as_ptr(), idx, &mut out_cap) };
        if !out_ptr.is_null() && info.offset >= 0 && info.size > 0 {
            let start = info.offset as usize;
            let end = start.saturating_add(info.size as usize).min(out_cap);
            if start < end {
                // SAFETY: `[start..end]` lies within `out_cap` bytes of the dequeued buffer.
                let bytes = unsafe { slice::from_raw_parts(out_ptr.add(start), end - start) };
                self.handle_output_bytes(bytes, info, units);
            }
        }
        // SAFETY: releases the dequeued output buffer back to `self.codec`.
        unsafe {
            let _ = AMediaCodec_releaseOutputBuffer(self.codec.as_ptr(), idx, false);
        }
    }

    fn handle_output_bytes(
        &mut self,
        bytes: &[u8],
        info: AMediaCodecBufferInfo,
        units: &mut Vec<EncodedUnit>,
    ) {
        if (info.flags & BUFFER_FLAG_CODEC_CONFIG) != 0 {
            self.codec_config_nals.clear();
            self.codec_config_nals.extend_from_slice(bytes);
            return;
        }
        let is_keyframe = (info.flags & BUFFER_FLAG_KEY_FRAME) != 0;
        let prepend_config =
            is_keyframe && !self.codec_config_nals.is_empty() && !has_h264_sps(bytes);
        let mut data = Vec::with_capacity(
            bytes.len()
                + if prepend_config {
                    self.codec_config_nals.len()
                } else {
                    0
                },
        );
        if prepend_config {
            data.extend_from_slice(&self.codec_config_nals);
        }
        data.extend_from_slice(bytes);
        let out_pts = u64::try_from(info.presentationTimeUs.max(0)).unwrap_or(0);
        units.push(EncodedUnit {
            data,
            timestamp: Duration::from_micros(out_pts),
            is_keyframe,
        });
    }

    pub(super) fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<(), EncoderError> {
        let bps = bitrate_bps.max(32_000);
        self.config.bitrate_bps = bps;
        let mut params = MediaFormat::new();
        params.set_i32("video-bitrate", i32::try_from(bps).unwrap_or(i32::MAX));
        self.apply_parameters(&params);
        Ok(())
    }

    pub(super) fn request_keyframe(&mut self) {
        self.force_next_keyframe = true;
    }

    fn apply_parameters(&self, params: &MediaFormat) {
        if let Some(set_params) = set_parameters_fn() {
            // SAFETY: `self.codec` and `params.as_ptr()` are valid NDK handles.
            let _ = unsafe { set_params(self.codec.as_ptr(), params.as_ptr()) };
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        // SAFETY: stops and deletes the owned `AMediaCodec` handle exactly once.
        unsafe {
            let _ = AMediaCodec_stop(self.codec.as_ptr());
            let _ = AMediaCodec_delete(self.codec.as_ptr());
        }
    }
}

fn submit_nv12_input(
    codec: NonNull<AMediaCodec>,
    nv12: &[u8],
    pts_us: u64,
) -> Result<(), EncoderError> {
    // SAFETY: `codec` is a started `AMediaCodec` owned by `Backend`.
    let input_idx = unsafe { AMediaCodec_dequeueInputBuffer(codec.as_ptr(), INPUT_TIMEOUT_US) };
    if input_idx < 0 {
        return Ok(());
    }
    let idx = input_idx as usize;
    let mut buf_size = 0usize;
    // SAFETY: retrieves the dequeued input buffer pointer and its capacity.
    let buf_ptr = unsafe { AMediaCodec_getInputBuffer(codec.as_ptr(), idx, &mut buf_size) };
    if buf_ptr.is_null() || buf_size == 0 {
        return Ok(());
    }
    let copy_len = nv12.len().min(buf_size);
    // SAFETY: `buf_ptr` is valid for `buf_size >= copy_len` bytes until queued.
    unsafe {
        slice::from_raw_parts_mut(buf_ptr, copy_len).copy_from_slice(&nv12[..copy_len]);
    }
    // SAFETY: queues the filled input buffer back to `codec`.
    let status =
        unsafe { AMediaCodec_queueInputBuffer(codec.as_ptr(), idx, 0, copy_len, pts_us, 0) };
    if status != media_status_t::AMEDIA_OK {
        return Err(EncoderError::Failed(format!(
            "AMediaCodec_queueInputBuffer failed: {status:?}"
        )));
    }
    Ok(())
}

fn open_encoder(config: EncoderConfig) -> Result<NonNull<AMediaCodec>, EncoderError> {
    let mut last_error = String::new();
    let i_frame_secs =
        i32::try_from(config.keyframe_interval.div_ceil(config.fps.max(1)).max(1)).unwrap_or(2);
    for color_format in [COLOR_FORMAT_YUV420_SEMIPLANAR, COLOR_FORMAT_YUV420_FLEXIBLE] {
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
        format.set_i32("color-format", color_format);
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
            return Ok(codec);
        }
        last_error = format!("color_format={color_format}: {status:?}");
        // SAFETY: deletes the unstarted encoder before retrying another color format.
        unsafe {
            let _ = AMediaCodec_delete(codec.as_ptr());
        }
    }
    Err(EncoderError::Configure(last_error))
}
