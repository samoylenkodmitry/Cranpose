//! Apple VideoToolbox (`VTCompressionSession`) low-latency hardware H.264 encoder for macOS and iOS.
#![expect(
    unsafe_code,
    reason = "VideoToolbox, CoreMedia, and CoreVideo are C frameworks invoked through raw pointers"
)]

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    slice,
    time::Duration,
};

use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMSampleBuffer, CMTime, CMTimeFlags, CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
    kCMSampleAttachmentKey_NotSync, kCMTimeInvalid, kCMVideoCodecType_H264,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeightOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ExpectedFrameRate, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_RealTime, kVTEncodeFrameOptionKey_ForceKeyFrame,
    kVTProfileLevel_H264_Baseline_AutoLevel,
};
use parking_lot::Mutex;

use super::{
    EncodeFrame, EncodedUnit, EncoderConfig, EncoderError, KeyframeRequest,
    config::{ANNEX_B_START_CODE, avcc_to_annex_b, frame_as_nv12, validate_config},
};
use crate::VideoCodec;

const TIMESCALE: i32 = 1_000_000;

struct OutputSink {
    units: Mutex<Vec<EncodedUnit>>,
}

pub(super) struct Backend {
    // Session drops before `sink` so the C callback never observes freed memory.
    session: Option<CFRetained<VTCompressionSession>>,
    sink: Box<OutputSink>,
    config: EncoderConfig,
    nv12_scratch: Vec<u8>,
    force_next_keyframe: bool,
}

// SAFETY: VTCompressionSession is thread-safe for serialized single-owner encoding, and `sink` is
// synchronized by `parking_lot::Mutex` and invalidated before drop.
unsafe impl Send for Backend {}

impl Backend {
    pub(super) fn new(config: EncoderConfig) -> Result<Self, EncoderError> {
        validate_config(&config)?;
        let sink = Box::new(OutputSink {
            units: Mutex::new(Vec::with_capacity(4)),
        });
        let refcon = ptr::from_ref(&*sink).cast_mut().cast::<c_void>();
        let mut raw = ptr::null_mut();
        // SAFETY: `refcon` points to heap-boxed `sink`, which stays pinned in place and outlives
        // `session` because `Drop` invalidates and drops `session` first.
        let status = unsafe {
            VTCompressionSession::create(
                None,
                i32::try_from(config.width).unwrap_or(i32::MAX),
                i32::try_from(config.height).unwrap_or(i32::MAX),
                kCMVideoCodecType_H264,
                None,
                None,
                None,
                Some(on_encoded_sample),
                refcon,
                NonNull::from(&mut raw),
            )
        };
        let session = NonNull::new(raw)
            .filter(|_| status == 0)
            // SAFETY: `VTCompressionSession::create` returned an owned +1 retained object.
            .map(|ptr| unsafe { CFRetained::from_raw(ptr) })
            .ok_or_else(|| {
                EncoderError::Configure(format!("VTCompressionSessionCreate failed: {status}"))
            })?;

        configure_session(&session, config)?;
        // SAFETY: prepares the valid VideoToolbox session before the first frame.
        let prep = unsafe { session.prepare_to_encode_frames() };
        if prep != 0 {
            log::debug!("video encoder: prepare_to_encode_frames status={prep}");
        }

        Ok(Self {
            session: Some(session),
            sink,
            config,
            nv12_scratch: Vec::new(),
            force_next_keyframe: true,
        })
    }

    pub(super) const fn is_available(codec: VideoCodec) -> bool {
        matches!(codec, VideoCodec::H264)
    }

    pub(super) fn encode(
        &mut self,
        frame: EncodeFrame<'_>,
    ) -> Result<Vec<EncodedUnit>, EncoderError> {
        let nv12 = frame_as_nv12(&self.config, &frame, &mut self.nv12_scratch)?;
        let Some(session) = &self.session else {
            return Err(EncoderError::Failed("encoder session closed".into()));
        };
        let width = self.config.width as usize;
        let height = self.config.height as usize;
        let pixel_buffer = create_nv12_pixel_buffer(width, height, nv12)?;
        let pts_us = i64::try_from(frame.timestamp.as_micros()).unwrap_or(i64::MAX);
        let pts = CMTime {
            value: pts_us,
            timescale: TIMESCALE,
            flags: CMTimeFlags::Valid,
            epoch: 0,
        };
        let duration = CMTime {
            value: i64::from(TIMESCALE) / i64::from(self.config.fps.max(1)),
            timescale: TIMESCALE,
            flags: CMTimeFlags::Valid,
            epoch: 0,
        };

        let want_keyframe =
            self.force_next_keyframe || matches!(frame.keyframe, KeyframeRequest::Force);
        self.force_next_keyframe = false;
        let frame_props = want_keyframe.then(force_keyframe_dictionary);
        let image_buf: &CVImageBuffer = pixel_buffer.as_ref();
        // SAFETY: `session`, `image_buf`, and optional `frame_props` are valid CoreFoundation/CoreVideo objects.
        let status = unsafe {
            session.encode_frame(
                image_buf,
                pts,
                duration,
                frame_props.as_deref(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status != 0 {
            return Err(EncoderError::Failed(format!(
                "VTCompressionSessionEncodeFrame failed: {status}"
            )));
        }
        // Complete up to `pts` so the frame emits with zero reorder buffering and deterministic
        // synchronous delivery without breaking the hardware reference chain.
        // SAFETY: `session` is valid and `pts` is a valid CMTime.
        let complete = unsafe { session.complete_frames(pts) };
        if complete != 0 {
            log::debug!("video encoder: complete_frames status={complete}");
        }

        let mut units = self.sink.units.lock();
        Ok(std::mem::take(&mut *units))
    }

    pub(super) fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<(), EncoderError> {
        let Some(session) = &self.session else {
            return Err(EncoderError::Failed("encoder session closed".into()));
        };
        let bps = bitrate_bps.max(32_000);
        self.config.bitrate_bps = bps;
        // SAFETY: `kVTCompressionPropertyKey_AverageBitRate` is a documented VideoToolbox CFString key.
        let key = unsafe { kVTCompressionPropertyKey_AverageBitRate };
        let val = CFNumber::new_i32(i32::try_from(bps).unwrap_or(i32::MAX));
        // SAFETY: `session`, `key`, and `val` are valid CF objects.
        let status = unsafe { VTSessionSetProperty(session, key, Some(val.as_ref())) };
        if status != 0 {
            return Err(EncoderError::Failed(format!(
                "set AverageBitRate failed: {status}"
            )));
        }
        Ok(())
    }

    pub(super) fn request_keyframe(&mut self) {
        self.force_next_keyframe = true;
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        if let Some(session) = self.session.take() {
            // SAFETY: invalidates the session before dropping `sink` so no callback runs afterward.
            unsafe {
                let _ = session.complete_frames(kCMTimeInvalid);
                session.invalidate();
            }
        }
    }
}

fn configure_session(
    session: &VTCompressionSession,
    config: EncoderConfig,
) -> Result<(), EncoderError> {
    let set_prop = |key: &CFString, value: &CFType| -> i32 {
        // SAFETY: `session`, `key`, and `value` are valid CoreFoundation references.
        unsafe { VTSessionSetProperty(session, key, Some(value)) }
    };
    // SAFETY: documented VideoToolbox constant property keys.
    unsafe {
        let _ = set_prop(
            kVTCompressionPropertyKey_RealTime,
            CFBoolean::new(true).as_ref(),
        );
        let _ = set_prop(
            kVTCompressionPropertyKey_AllowFrameReordering,
            CFBoolean::new(false).as_ref(),
        );
        let _ = set_prop(
            kVTCompressionPropertyKey_ProfileLevel,
            kVTProfileLevel_H264_Baseline_AutoLevel.as_ref(),
        );
        let bitrate = CFNumber::new_i32(i32::try_from(config.bitrate_bps).unwrap_or(i32::MAX));
        let _ = set_prop(kVTCompressionPropertyKey_AverageBitRate, bitrate.as_ref());
        let fps = CFNumber::new_i32(i32::try_from(config.fps).unwrap_or(30));
        let _ = set_prop(kVTCompressionPropertyKey_ExpectedFrameRate, fps.as_ref());
        let kf = CFNumber::new_i32(i32::try_from(config.keyframe_interval.max(1)).unwrap_or(60));
        let _ = set_prop(kVTCompressionPropertyKey_MaxKeyFrameInterval, kf.as_ref());
        let kf_secs =
            (f64::from(config.keyframe_interval.max(1)) / f64::from(config.fps.max(1))).max(1.0);
        let kf_dur = CFNumber::new_f64(kf_secs);
        let _ = set_prop(
            kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration,
            kf_dur.as_ref(),
        );
    }
    Ok(())
}

fn force_keyframe_dictionary() -> CFRetained<CFDictionary> {
    // SAFETY: `kVTEncodeFrameOptionKey_ForceKeyFrame` is a VideoToolbox constant CFString.
    let key: &CFString = unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame };
    let val = CFBoolean::new(true);
    let keys: [*const c_void; 1] = [ptr::from_ref(key).cast()];
    let values: [*const c_void; 1] = [ptr::from_ref(val).cast()];
    // SAFETY: keys and values point to valid CFType objects for the duration of dictionary creation.
    unsafe {
        CFDictionary::new(
            None,
            keys.as_ptr().cast_mut(),
            values.as_ptr().cast_mut(),
            1,
            &objc2_core_foundation::kCFTypeDictionaryKeyCallBacks,
            &objc2_core_foundation::kCFTypeDictionaryValueCallBacks,
        )
    }
    .expect("CoreFoundation dictionary allocation")
}

fn create_nv12_pixel_buffer(
    width: usize,
    height: usize,
    nv12: &[u8],
) -> Result<CFRetained<CVPixelBuffer>, EncoderError> {
    let mut raw = ptr::null_mut();
    // SAFETY: allocates a new NV12 CVPixelBuffer of validated even dimensions.
    let status = unsafe {
        CVPixelBufferCreate(
            None,
            width,
            height,
            kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
            None,
            NonNull::from(&mut raw),
        )
    };
    let pb = NonNull::new(raw)
        .filter(|_| status == 0)
        // SAFETY: `CVPixelBufferCreate` returns an owned +1 retained buffer on success.
        .map(|ptr| unsafe { CFRetained::from_raw(ptr) })
        .ok_or_else(|| EncoderError::Failed(format!("CVPixelBufferCreate failed: {status}")))?;

    let flags = CVPixelBufferLockFlags(0);
    // SAFETY: pairs with `CVPixelBufferUnlockBaseAddress` before returning.
    unsafe { CVPixelBufferLockBaseAddress(&pb, flags) };

    let y_len = width * height;
    let uv_rows = height / 2;
    let y_base = CVPixelBufferGetBaseAddressOfPlane(&pb, 0).cast::<u8>();
    let y_stride = CVPixelBufferGetBytesPerRowOfPlane(&pb, 0);
    let y_plane_h = CVPixelBufferGetHeightOfPlane(&pb, 0).min(height);
    if !y_base.is_null() && y_stride >= width {
        for y in 0..y_plane_h {
            // SAFETY: pixel buffer is write-locked and row lies within plane 0 bounds.
            let dst = unsafe { slice::from_raw_parts_mut(y_base.add(y * y_stride), width) };
            dst.copy_from_slice(&nv12[y * width..(y + 1) * width]);
        }
    }

    let uv_base = CVPixelBufferGetBaseAddressOfPlane(&pb, 1).cast::<u8>();
    let uv_stride = CVPixelBufferGetBytesPerRowOfPlane(&pb, 1);
    let uv_plane_h = CVPixelBufferGetHeightOfPlane(&pb, 1).min(uv_rows);
    if !uv_base.is_null() && uv_stride >= width {
        for y in 0..uv_plane_h {
            // SAFETY: pixel buffer is write-locked and row lies within plane 1 bounds.
            let dst = unsafe { slice::from_raw_parts_mut(uv_base.add(y * uv_stride), width) };
            let src_off = y_len + y * width;
            dst.copy_from_slice(&nv12[src_off..src_off + width]);
        }
    }

    // SAFETY: matches `CVPixelBufferLockBaseAddress` above.
    unsafe { CVPixelBufferUnlockBaseAddress(&pb, flags) };
    Ok(pb)
}

unsafe fn sample_is_keyframe(sample: &CMSampleBuffer) -> bool {
    // SAFETY: queries attachments array from valid CMSampleBuffer without creating one.
    unsafe {
        sample
            .sample_attachments_array(false)
            .and_then(|arr| {
                if arr.count() == 0 {
                    return None;
                }
                let dict_ptr = arr.value_at_index(0).cast::<CFDictionary>();
                if dict_ptr.is_null() {
                    return None;
                }
                let dict = &*dict_ptr;
                let not_sync_key: *const c_void =
                    ptr::from_ref(kCMSampleAttachmentKey_NotSync).cast();
                let mut val_ptr: *const c_void = ptr::null();
                if dict.value_if_present(not_sync_key, &mut val_ptr) && !val_ptr.is_null() {
                    let cf_bool = &*val_ptr.cast::<CFBoolean>();
                    Some(!cf_bool.value())
                } else {
                    Some(true)
                }
            })
            .unwrap_or(true)
    }
}

unsafe fn extract_h264_params_and_nal_len(
    sample: &CMSampleBuffer,
    include_params: KeyframeRequest,
    annex_b: &mut Vec<u8>,
) -> usize {
    let mut nal_length_size = 4usize;
    // SAFETY: reads format description and H.264 SPS/PPS parameter sets from valid CMSampleBuffer.
    let Some(desc) = (unsafe { sample.format_description() }) else {
        return nal_length_size;
    };
    let mut count = 0usize;
    let mut nal_hdr_len = 4i32;
    // SAFETY: queries parameter set count and NAL length size from valid CMFormatDescription.
    let q = unsafe {
        CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            &desc,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut count,
            &mut nal_hdr_len,
        )
    };
    if q != 0 {
        return nal_length_size;
    }
    nal_length_size = usize::try_from(nal_hdr_len).unwrap_or(4).clamp(1, 4);
    if !matches!(include_params, KeyframeRequest::Force) {
        return nal_length_size;
    }
    for idx in 0..count {
        let mut ps_ptr: *const u8 = ptr::null();
        let mut ps_len = 0usize;
        // SAFETY: queries parameter set `idx` within `0..count`.
        let ps_status = unsafe {
            CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                &desc,
                idx,
                &mut ps_ptr,
                &mut ps_len,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if ps_status == 0 && !ps_ptr.is_null() && ps_len > 0 {
            // SAFETY: `ps_ptr` points to `ps_len` bytes owned by `desc`.
            let ps = unsafe { slice::from_raw_parts(ps_ptr, ps_len) };
            annex_b.extend_from_slice(&ANNEX_B_START_CODE);
            annex_b.extend_from_slice(ps);
        }
    }
    nal_length_size
}

unsafe fn sample_timestamp(sample: &CMSampleBuffer) -> Duration {
    // SAFETY: reads valid presentation timestamp from CMSampleBuffer.
    let pts = unsafe { sample.presentation_time_stamp() };
    let micros = if pts.timescale > 0 {
        (i128::from(pts.value) * i128::from(TIMESCALE) / i128::from(pts.timescale)).max(0)
    } else {
        0
    };
    Duration::from_micros(u64::try_from(micros).unwrap_or(0))
}

unsafe extern "C-unwind" fn on_encoded_sample(
    output_callback_ref_con: *mut c_void,
    _source_frame_ref_con: *mut c_void,
    status: i32,
    info_flags: VTEncodeInfoFlags,
    sample_buffer: *mut CMSampleBuffer,
) {
    if status != 0
        || info_flags.contains(VTEncodeInfoFlags::FrameDropped)
        || sample_buffer.is_null()
        || output_callback_ref_con.is_null()
    {
        return;
    }
    // SAFETY: `output_callback_ref_con` is the pinned `OutputSink` alive until session invalidation.
    let sink = unsafe { &*output_callback_ref_con.cast::<OutputSink>() };
    // SAFETY: VideoToolbox guarantees `sample_buffer` is valid for the duration of the callback.
    let sample = unsafe { &*sample_buffer };

    // SAFETY: `sample` is valid for the callback duration.
    let is_keyframe = unsafe { sample_is_keyframe(sample) };
    let param_mode = if is_keyframe {
        KeyframeRequest::Force
    } else {
        KeyframeRequest::Auto
    };
    let mut annex_b = Vec::new();
    // SAFETY: `sample` is valid for the callback duration.
    let nal_length_size =
        unsafe { extract_h264_params_and_nal_len(sample, param_mode, &mut annex_b) };

    // SAFETY: reads CMBlockBuffer payload from valid CMSampleBuffer.
    let Some(block) = (unsafe { sample.data_buffer() }) else {
        return;
    };
    // SAFETY: queries byte length of valid CMBlockBuffer.
    let total_len = unsafe { block.data_length() };
    if total_len == 0 {
        return;
    }
    let mut avcc = vec![0u8; total_len];
    // SAFETY: copies `total_len` bytes into `avcc`.
    let copy_status =
        unsafe { block.copy_data_bytes(0, total_len, NonNull::from(&mut avcc[0]).cast()) };
    if copy_status != 0 {
        return;
    }
    avcc_to_annex_b(&avcc, nal_length_size, &mut annex_b);
    if annex_b.is_empty() {
        return;
    }

    // SAFETY: `sample` is valid for the callback duration.
    let timestamp = unsafe { sample_timestamp(sample) };
    sink.units.lock().push(EncodedUnit {
        data: annex_b,
        timestamp,
        is_keyframe,
    });
}
