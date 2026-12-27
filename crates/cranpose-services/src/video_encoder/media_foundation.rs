//! Windows Media Foundation low-latency H.264 encoder MFT.
#![expect(
    unsafe_code,
    reason = "Media Foundation transforms, media types, and sample buffers are Win32 COM APIs"
)]

use std::{ptr, slice, time::Duration};

use windows::{
    Win32::{
        Media::MediaFoundation::{
            CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode,
            CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFActivate,
            IMFMediaBuffer, IMFMediaType, IMFSample, IMFTransform, MF_E_TRANSFORM_NEED_MORE_INPUT,
            MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
            MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE, MF_VERSION, MFCreateMediaType,
            MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFShutdown, MFStartup,
            MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG, MFT_ENUM_FLAG_HARDWARE,
            MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_COMMAND_FLUSH,
            MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
            MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
            MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
            MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12,
            MFVideoInterlace_Progressive, eAVEncCommonRateControlMode_CBR, eAVEncH264VProfile_Base,
        },
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
            Variant::VARIANT,
        },
    },
    core::Interface,
};

use super::{
    EncodeFrame, EncodedUnit, EncoderConfig, EncoderError, KeyframeRequest,
    config::{frame_as_nv12, has_h264_sps, validate_config},
};
use crate::VideoCodec;

pub(super) struct Backend {
    transform: IMFTransform,
    mft_provides_output: bool,
    output_buf_size: u32,
    config: EncoderConfig,
    nv12_scratch: Vec<u8>,
    force_next_keyframe: bool,
    com_initialized: bool,
}

// SAFETY: `Backend` initializes MTA COM and exclusively owns its synchronous MFT via `&mut self`.
unsafe impl Send for Backend {}

impl Backend {
    pub(super) fn new(config: EncoderConfig) -> Result<Self, EncoderError> {
        validate_config(&config)?;
        // SAFETY: initializes COM on the calling thread for Media Foundation activation.
        let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let com_initialized = com_hr.is_ok();
        // SAFETY: pairs with `MFShutdown` in `Drop`.
        unsafe { MFStartup(MF_VERSION, 0) }
            .map_err(|err| EncoderError::Configure(format!("MFStartup: {err}")))?;

        let Some(transform) = activate_encoder_mft() else {
            // SAFETY: balances `MFStartup` and `CoInitializeEx` on early failure.
            unsafe {
                let _ = MFShutdown();
                if com_initialized {
                    CoUninitialize();
                }
            }
            return Err(EncoderError::Unavailable);
        };

        let setup = configure_mft(&transform, config);
        let (mft_provides_output, output_buf_size) = match setup {
            Ok(info) => info,
            Err(err) => {
                // SAFETY: balances `MFStartup` and `CoInitializeEx` on setup error.
                unsafe {
                    let _ = MFShutdown();
                    if com_initialized {
                        CoUninitialize();
                    }
                }
                return Err(err);
            }
        };

        Ok(Self {
            transform,
            mft_provides_output,
            output_buf_size,
            config,
            nv12_scratch: Vec::new(),
            force_next_keyframe: true,
            com_initialized,
        })
    }

    pub(super) fn is_available(codec: VideoCodec) -> bool {
        if codec != VideoCodec::H264 {
            return false;
        }
        // SAFETY: probes available synchronous H.264 encoder MFTs.
        let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let mf_ok = unsafe { MFStartup(MF_VERSION, 0) }.is_ok();
        let found = mf_ok && activate_encoder_mft().is_some();
        // SAFETY: balances probe initialization.
        unsafe {
            if mf_ok {
                let _ = MFShutdown();
            }
            if com_ok {
                CoUninitialize();
            }
        }
        found
    }

    pub(super) fn encode(
        &mut self,
        frame: EncodeFrame<'_>,
    ) -> Result<Vec<EncodedUnit>, EncoderError> {
        if self.force_next_keyframe || matches!(frame.keyframe, KeyframeRequest::Force) {
            self.force_next_keyframe = false;
            if let Ok(codec_api) = self.transform.cast::<ICodecAPI>() {
                let force = VARIANT::from(1u32);
                // SAFETY: requests an immediate IDR from the MFT via ICodecAPI.
                let _ = unsafe { codec_api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &force) };
            }
        }
        let nv12 = frame_as_nv12(&self.config, &frame, &mut self.nv12_scratch)?;

        let pts_100ns = i64::try_from(frame.timestamp.as_nanos() / 100).unwrap_or(i64::MAX);
        let dur_100ns = 10_000_000i64 / i64::from(self.config.fps.max(1));
        let sample = create_input_sample(nv12, pts_100ns, dur_100ns)?;
        // SAFETY: feeds one NV12 sample to input stream 0 of the valid MFT.
        unsafe { self.transform.ProcessInput(0, &sample, 0) }
            .map_err(|err| EncoderError::Failed(format!("ProcessInput: {err}")))?;

        let mut units = Vec::new();
        for _ in 0..4 {
            let mut out_sample = if self.mft_provides_output {
                None
            } else {
                Some(create_output_sample(self.output_buf_size.max(65_536))?)
            };
            let mut out_buf = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(out_sample.take()),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            };
            let mut status = 0u32;
            // SAFETY: polls one output frame from stream 0 of the synchronous MFT.
            let res = unsafe {
                self.transform
                    .ProcessOutput(0, slice::from_mut(&mut out_buf), &mut status)
            };
            // SAFETY: takes ownership back of COM pointers stored in `ManuallyDrop`.
            let produced = unsafe { std::mem::ManuallyDrop::take(&mut out_buf.pSample) };
            let _events = unsafe { std::mem::ManuallyDrop::take(&mut out_buf.pEvents) };

            match res {
                Ok(()) => {
                    if let Some(sample) = produced
                        && let Some(unit) = extract_encoded_sample(&sample)?
                    {
                        units.push(unit);
                    }
                }
                Err(err) if err.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                Err(err) => {
                    return Err(EncoderError::Failed(format!("ProcessOutput: {err}")));
                }
            }
        }
        Ok(units)
    }

    pub(super) fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<(), EncoderError> {
        let bps = bitrate_bps.max(32_000);
        self.config.bitrate_bps = bps;
        if let Ok(codec_api) = self.transform.cast::<ICodecAPI>() {
            let rate = VARIANT::from(bps);
            // SAFETY: updates average bitrate via ICodecAPI.
            let _ = unsafe { codec_api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &rate) };
        }
        Ok(())
    }

    pub(super) fn request_keyframe(&mut self) {
        self.force_next_keyframe = true;
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        // SAFETY: flushes MFT and balances Media Foundation / COM lifetime.
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = MFShutdown();
            if self.com_initialized {
                CoUninitialize();
            }
        }
    }
}

fn activate_encoder_mft() -> Option<IMFTransform> {
    let out_info = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    for flags in [
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
        MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
    ] {
        if let Some(mft) = enumerate_first_encoder(flags, &out_info) {
            return Some(mft);
        }
    }
    None
}

fn enumerate_first_encoder(
    flags: MFT_ENUM_FLAG,
    output_type: &MFT_REGISTER_TYPE_INFO,
) -> Option<IMFTransform> {
    let mut activates: *mut Option<IMFActivate> = ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: `MFTEnumEx` allocates a COM task-memory array freed via `CoTaskMemFree` below.
    let hr = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags,
            None,
            Some(output_type),
            &mut activates,
            &mut count,
        )
    };
    if hr.is_err() || activates.is_null() {
        return None;
    }
    let mut found = None;
    // SAFETY: `activates` holds `count` elements allocated by `MFTEnumEx`.
    let entries = unsafe { slice::from_raw_parts_mut(activates, count as usize) };
    for entry in entries.iter_mut() {
        if let Some(act) = entry.take()
            && found.is_none()
            // SAFETY: instantiates the enumerated encoder MFT.
            && let Ok(mft) = unsafe { act.ActivateObject::<IMFTransform>() }
        {
            found = Some(mft);
        }
    }
    // SAFETY: releases the array allocated by `MFTEnumEx`.
    unsafe { CoTaskMemFree(Some(activates.cast())) };
    found
}

fn set_mft_output_type(
    transform: &IMFTransform,
    config: EncoderConfig,
    packed_size: u64,
    packed_fps: u64,
    interlace: u32,
) -> Result<(), EncoderError> {
    // SAFETY: creates and populates the output H.264 IMFMediaType.
    let out_type: IMFMediaType = unsafe { MFCreateMediaType() }
        .map_err(|err| EncoderError::Configure(format!("MFCreateMediaType out: {err}")))?;
    // SAFETY: configures output media type attributes for stream 0.
    unsafe {
        out_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .and_then(|()| out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264))
            .and_then(|()| out_type.SetUINT32(&MF_MT_AVG_BITRATE, config.bitrate_bps))
            .and_then(|()| out_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size))
            .and_then(|()| out_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps))
            .and_then(|()| out_type.SetUINT32(&MF_MT_INTERLACE_MODE, interlace))
            .and_then(|()| {
                out_type.SetUINT32(
                    &MF_MT_MPEG2_PROFILE,
                    u32::try_from(eAVEncH264VProfile_Base.0).unwrap_or(66),
                )
            })
            .and_then(|()| transform.SetOutputType(0, &out_type, 0))
    }
    .map_err(|err| EncoderError::Configure(format!("SetOutputType: {err}")))
}

fn set_mft_input_type(
    transform: &IMFTransform,
    packed_size: u64,
    packed_fps: u64,
    interlace: u32,
) -> Result<(), EncoderError> {
    // SAFETY: creates and populates the input NV12 IMFMediaType.
    let in_type: IMFMediaType = unsafe { MFCreateMediaType() }
        .map_err(|err| EncoderError::Configure(format!("MFCreateMediaType in: {err}")))?;
    // SAFETY: configures NV12 input media type attributes for stream 0.
    unsafe {
        in_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .and_then(|()| in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12))
            .and_then(|()| in_type.SetUINT64(&MF_MT_FRAME_SIZE, packed_size))
            .and_then(|()| in_type.SetUINT64(&MF_MT_FRAME_RATE, packed_fps))
            .and_then(|()| in_type.SetUINT32(&MF_MT_INTERLACE_MODE, interlace))
            .and_then(|()| transform.SetInputType(0, &in_type, 0))
    }
    .map_err(|err| EncoderError::Configure(format!("SetInputType: {err}")))
}

fn configure_mft(
    transform: &IMFTransform,
    config: EncoderConfig,
) -> Result<(bool, u32), EncoderError> {
    let packed_size = (u64::from(config.width) << 32) | u64::from(config.height);
    let packed_fps = (u64::from(config.fps.max(1)) << 32) | 1u64;
    let interlace = u32::try_from(MFVideoInterlace_Progressive.0).unwrap_or(2);
    set_mft_output_type(transform, config, packed_size, packed_fps, interlace)?;
    set_mft_input_type(transform, packed_size, packed_fps, interlace)?;

    if let Ok(codec_api) = transform.cast::<ICodecAPI>() {
        let low_latency = VARIANT::from(true);
        let cbr = VARIANT::from(u32::try_from(eAVEncCommonRateControlMode_CBR.0).unwrap_or(0));
        let rate = VARIANT::from(config.bitrate_bps);
        // SAFETY: sets optional low-latency and rate-control properties on the encoder MFT.
        unsafe {
            let _ = codec_api.SetValue(&CODECAPI_AVLowLatencyMode, &low_latency);
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonRateControlMode, &cbr);
            let _ = codec_api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &rate);
        }
    }

    // SAFETY: queries stream 0 output buffer requirements and begins streaming.
    let info = unsafe { transform.GetOutputStreamInfo(0) }
        .map_err(|err| EncoderError::Configure(format!("GetOutputStreamInfo: {err}")))?;
    let provides_flags = u32::try_from(
        MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0,
    )
    .unwrap_or(0);
    // SAFETY: starts Media Foundation transform streaming.
    unsafe {
        let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
        let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
    }
    Ok(((info.dwFlags & provides_flags) != 0, info.cbSize))
}

fn create_input_sample(
    data: &[u8],
    pts_100ns: i64,
    dur_100ns: i64,
) -> Result<IMFSample, EncoderError> {
    let len = u32::try_from(data.len())
        .map_err(|_| EncoderError::InvalidFrame("frame exceeds u32 byte length"))?;
    // SAFETY: allocates an IMFSample + IMFMediaBuffer and copies `data` into it.
    unsafe {
        let sample = MFCreateSample()
            .map_err(|err| EncoderError::Failed(format!("MFCreateSample: {err}")))?;
        let buffer = MFCreateMemoryBuffer(len)
            .map_err(|err| EncoderError::Failed(format!("MFCreateMemoryBuffer: {err}")))?;
        let mut ptr_out = ptr::null_mut();
        buffer
            .Lock(&mut ptr_out, None, None)
            .map_err(|err| EncoderError::Failed(format!("IMFMediaBuffer::Lock: {err}")))?;
        slice::from_raw_parts_mut(ptr_out, data.len()).copy_from_slice(data);
        buffer
            .Unlock()
            .map_err(|err| EncoderError::Failed(format!("IMFMediaBuffer::Unlock: {err}")))?;
        buffer
            .SetCurrentLength(len)
            .map_err(|err| EncoderError::Failed(format!("SetCurrentLength: {err}")))?;
        sample
            .AddBuffer(&buffer)
            .map_err(|err| EncoderError::Failed(format!("AddBuffer: {err}")))?;
        let _ = sample.SetSampleTime(pts_100ns);
        let _ = sample.SetSampleDuration(dur_100ns);
        Ok(sample)
    }
}

fn create_output_sample(size: u32) -> Result<IMFSample, EncoderError> {
    // SAFETY: allocates an output IMFSample backed by `size` bytes.
    unsafe {
        let sample = MFCreateSample()
            .map_err(|err| EncoderError::Failed(format!("MFCreateSample out: {err}")))?;
        let buffer = MFCreateMemoryBuffer(size)
            .map_err(|err| EncoderError::Failed(format!("MFCreateMemoryBuffer out: {err}")))?;
        sample
            .AddBuffer(&buffer)
            .map_err(|err| EncoderError::Failed(format!("AddBuffer out: {err}")))?;
        Ok(sample)
    }
}

fn extract_encoded_sample(sample: &IMFSample) -> Result<Option<EncodedUnit>, EncoderError> {
    // SAFETY: reads contiguous compressed output buffer from valid IMFSample.
    unsafe {
        let buffer: IMFMediaBuffer = sample
            .ConvertToContiguousBuffer()
            .map_err(|err| EncoderError::Failed(format!("ConvertToContiguousBuffer: {err}")))?;
        let mut data_ptr = ptr::null_mut();
        let mut cur_len = 0u32;
        buffer
            .Lock(&mut data_ptr, None, Some(&mut cur_len))
            .map_err(|err| EncoderError::Failed(format!("Lock out: {err}")))?;
        let bytes = if !data_ptr.is_null() && cur_len > 0 {
            slice::from_raw_parts(data_ptr, cur_len as usize).to_vec()
        } else {
            Vec::new()
        };
        let _ = buffer.Unlock();
        if bytes.is_empty() {
            return Ok(None);
        }
        let pts_100ns = sample.GetSampleTime().unwrap_or(0).max(0);
        let pts_us = u64::try_from(pts_100ns / 10).unwrap_or(0);
        let is_keyframe = has_h264_sps(&bytes);
        Ok(Some(EncodedUnit {
            data: bytes,
            timestamp: Duration::from_micros(pts_us),
            is_keyframe,
        }))
    }
}
