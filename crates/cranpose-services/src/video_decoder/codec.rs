//! The codecs of a video stream.

/// The codec of a video stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    /// H.264 (AVC) in Annex-B form: NAL units after start codes.
    H264,
    /// H.265 (HEVC) in Annex-B form.
    Hevc,
    /// VP8 with one coded frame per access unit.
    Vp8,
    /// VP9: one frame or superframe in each access unit.
    Vp9,
    /// AV1: one temporal unit of OBUs in each access unit.
    Av1,
}

impl VideoCodec {
    /// Whether the decoder expects NAL units with Annex B start codes.
    #[must_use]
    pub const fn uses_annex_b(self) -> bool {
        matches!(self, Self::H264 | Self::Hevc)
    }

    /// The codec's MIME type, which Android's media codecs name it by: `video/avc` for H.264,
    /// `video/hevc` for HEVC, `video/x-vnd.on2.vp9` for VP9, and `video/av01` for AV1.
    pub fn mime(self) -> &'static str {
        match self {
            Self::H264 => "video/avc",
            Self::Hevc => "video/hevc",
            Self::Vp8 => "video/x-vnd.on2.vp8",
            Self::Vp9 => "video/x-vnd.on2.vp9",
            Self::Av1 => "video/av01",
        }
    }
}
