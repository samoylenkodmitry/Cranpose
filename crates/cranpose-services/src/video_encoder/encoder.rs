//! Cross-platform hardware video encoder handle.

#[cfg(target_os = "linux")]
use super::linux_encoder::Backend;
#[cfg(target_os = "android")]
use super::media_codec::Backend;
#[cfg(target_os = "windows")]
use super::media_foundation::Backend;
#[cfg(not(any(
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "windows",
    target_os = "linux",
)))]
use super::unavailable::Backend;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use super::video_toolbox::Backend;
use super::{EncodeFrame, EncodedUnit, EncoderConfig, EncoderError};
use crate::VideoCodec;

/// A low-latency hardware video encoder for one real-time stream.
///
/// Feed raw NV12 or RGBA8 pictures through [`encode`](Self::encode) from a single thread at a
/// time. Encoded frames are returned as Annex-B access units with `SPS` and `PPS` prepended on
/// every keyframe.
pub struct VideoEncoder {
    backend: Backend,
}

impl VideoEncoder {
    /// Opens a low-latency hardware encoder for `config`.
    ///
    /// Returns [`EncoderError::Unavailable`] on platforms without a supported encoder backend.
    pub fn new(config: EncoderConfig) -> Result<Self, EncoderError> {
        let backend = Backend::new(config)?;
        Ok(Self { backend })
    }

    /// Returns `true` when this platform exposes a real-time encoder for `codec`.
    pub fn is_available(codec: VideoCodec) -> bool {
        Backend::is_available(codec)
    }

    /// Encodes one raw picture and returns any completed Annex-B access units.
    pub fn encode(&mut self, frame: EncodeFrame<'_>) -> Result<Vec<EncodedUnit>, EncoderError> {
        self.backend.encode(frame)
    }

    /// Adjusts the target average bit rate in bits per second without recreating the encoder.
    pub fn set_bitrate(&mut self, bitrate_bps: u32) -> Result<(), EncoderError> {
        self.backend.set_bitrate(bitrate_bps)
    }

    /// Requests that the next encoded picture be emitted as an IDR keyframe with inline
    /// parameter sets (`SPS`/`PPS`).
    pub fn request_keyframe(&mut self) {
        self.backend.request_keyframe();
    }
}
