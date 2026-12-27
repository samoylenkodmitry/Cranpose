//! Hardware video encoding for real-time video calls and streaming.
//!
//! An app makes a [`VideoEncoder`] for a codec, picture size, frame rate and target bit rate,
//! feeds raw NV12 or RGBA8 frames via [`VideoEncoder::encode`], and receives Annex-B access units
//! ready for packetization or recording. Every keyframe carries its parameter sets (`SPS`/`PPS`)
//! inline so receivers joining late or recovering from packet loss can decode immediately.
//!
//! macOS and iOS encode through VideoToolbox (`VTCompressionSession`), Android encodes through
//! `AMediaCodec`, Linux loads `libavcodec` dynamically (`h264_vaapi`, `h264_nvenc`, `libx264`, or
//! `libopenh264`), and Windows encodes through Media Foundation. Other platforms (such as CranOS,
//! watchOS, and the web) report [`EncoderError::Unavailable`].

mod config;
mod encoder;
#[cfg(target_os = "linux")]
mod linux_encoder;
#[cfg(target_os = "android")]
mod media_codec;
#[cfg(target_os = "windows")]
mod media_foundation;
#[cfg(not(any(
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "windows",
    target_os = "linux",
)))]
mod unavailable;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod video_toolbox;

pub use config::{
    EncodeFrame, EncodedUnit, EncoderConfig, EncoderError, EncoderInputFormat, KeyframeRequest,
};
pub use encoder::VideoEncoder;
