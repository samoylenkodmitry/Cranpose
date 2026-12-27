//! Fallback encoder backend for platforms without a native hardware encoder.

use std::convert::Infallible;

use super::{EncodeFrame, EncodedUnit, EncoderConfig, EncoderError};
use crate::VideoCodec;

pub(super) struct Backend(Infallible);

impl Backend {
    pub(super) fn new(_config: EncoderConfig) -> Result<Self, EncoderError> {
        Err(EncoderError::Unavailable)
    }

    pub(super) const fn is_available(_codec: VideoCodec) -> bool {
        false
    }

    pub(super) fn encode(
        &mut self,
        _frame: EncodeFrame<'_>,
    ) -> Result<Vec<EncodedUnit>, EncoderError> {
        match self.0 {}
    }

    pub(super) fn set_bitrate(&mut self, _bitrate_bps: u32) -> Result<(), EncoderError> {
        match self.0 {}
    }

    pub(super) fn request_keyframe(&mut self) {
        match self.0 {}
    }
}
