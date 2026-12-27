//! Low-latency video encoding for real-time video calls and streaming.
//!
//! An app makes a [`VideoEncoder`] for a codec, picture size, frame rate and target bit rate,
//! feeds raw NV12 or RGBA8 frames via [`VideoEncoder::encode`], and receives Annex-B access units
//! ready for packetization or recording. Every keyframe carries its parameter sets (`SPS`/`PPS`)
//! inline so receivers joining late or recovering from packet loss can decode immediately. The
//! `SPS` names the colors of the pictures: full range and the BT.601 matrix.
//!
//! macOS and iOS encode through VideoToolbox (`VTCompressionSession`) and Android through
//! `AMediaCodec`, both on the device's video hardware where it has any. Linux loads `libavcodec`
//! at run time and takes the first of `libx264`, `libopenh264` and `h264_nvenc`. Windows takes a
//! synchronous encoder of Media Foundation, which runs on the CPU. Other platforms (such as
//! CranOS, watchOS, and the web) report [`EncoderError::Unavailable`].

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
