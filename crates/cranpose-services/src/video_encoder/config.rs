//! Configuration, frame input, encoded output, and error types for [`VideoEncoder`](super::VideoEncoder).

use std::time::Duration;

use thiserror::Error;

use crate::VideoCodec;

/// Pixel format of a raw video frame handed to [`VideoEncoder::encode`](super::VideoEncoder::encode).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EncoderInputFormat {
    /// Bi-planar 8-bit 4:2:0 YCbCr (full-resolution luma plane followed by interleaved `U,V` plane).
    ///
    /// The samples use the full range 0 to 255 and the BT.601 matrix, as in
    /// [`FrameFormat::Nv12`](crate::FrameFormat::Nv12) of a camera frame. The stream names both.
    Nv12,
    /// Tightly packed 8-bit red-green-blue-alpha pixels (`width * height * 4` bytes).
    Rgba8,
}

/// Whether the encoder should emit an immediate random-access keyframe for this picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyframeRequest {
    /// Let the encoder's configured keyframe interval decide.
    #[default]
    Auto,
    /// Emit an IDR keyframe with inline parameter sets (`SPS`/`PPS`) for this picture.
    Force,
}

/// Parameters for opening a [`VideoEncoder`](super::VideoEncoder).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderConfig {
    /// Output elementary stream codec (currently [`VideoCodec::H264`]).
    pub codec: VideoCodec,
    /// Encoded picture width in pixels (must be at least 16 and even).
    pub width: u32,
    /// Encoded picture height in pixels (must be at least 16 and even).
    pub height: u32,
    /// Target frame rate in frames per second.
    pub fps: u32,
    /// Target average bit rate in bits per second.
    pub bitrate_bps: u32,
    /// Maximum distance between periodic keyframes, in frames.
    pub keyframe_interval: u32,
}

impl EncoderConfig {
    /// Creates an encoder configuration for `codec` at `width` by `height` pixels with sensible
    /// real-time defaults (30 fps, 900 kbps, 2-second keyframe interval).
    pub const fn new(codec: VideoCodec, width: u32, height: u32) -> Self {
        Self {
            codec,
            width,
            height,
            fps: 30,
            bitrate_bps: 900_000,
            keyframe_interval: 60,
        }
    }

    /// Sets the expected frame rate in frames per second.
    pub const fn with_fps(mut self, fps: u32) -> Self {
        self.fps = fps;
        self
    }

    /// Sets the target average bit rate in bits per second.
    pub const fn with_bitrate_bps(mut self, bitrate_bps: u32) -> Self {
        self.bitrate_bps = bitrate_bps;
        self
    }

    /// Sets the maximum interval between periodic keyframes, in frames.
    pub const fn with_keyframe_interval(mut self, frames: u32) -> Self {
        self.keyframe_interval = frames;
        self
    }
}

/// One raw picture submitted to [`VideoEncoder::encode`](super::VideoEncoder::encode).
#[derive(Clone, Copy, Debug)]
pub struct EncodeFrame<'a> {
    /// Width of the picture in pixels; must match [`EncoderConfig::width`].
    pub width: u32,
    /// Height of the picture in pixels; must match [`EncoderConfig::height`].
    pub height: u32,
    /// Pixel memory layout of [`data`](Self::data).
    pub format: EncoderInputFormat,
    /// Tightly packed raw pixel bytes.
    pub data: &'a [u8],
    /// Monotonic presentation timestamp of this picture.
    pub timestamp: Duration,
    /// Keyframe forcing policy for this picture.
    pub keyframe: KeyframeRequest,
}

/// One compressed Annex-B video access unit emitted by [`VideoEncoder`](super::VideoEncoder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedUnit {
    /// Annex-B NAL units (`00 00 00 01 <NAL>...`). Keyframes include `SPS` and `PPS` inline.
    pub data: Vec<u8>,
    /// Presentation timestamp corresponding to this encoded picture.
    pub timestamp: Duration,
    /// `true` when this access unit is an IDR random-access keyframe.
    pub is_keyframe: bool,
}

#[cfg(any(
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "windows",
    target_os = "linux",
))]
impl EncodedUnit {
    // Each backend passes its units through here, so that each keyframe names its colours.
    pub(super) fn with_named_colors(mut self) -> Self {
        if self.is_keyframe {
            crate::video_decoder::name_h264_colors(&mut self.data);
        }
        self
    }
}

/// Why a [`VideoEncoder`](super::VideoEncoder) operation failed.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum EncoderError {
    /// The platform encoder does not support the requested codec.
    #[error("video encoder does not support {0:?}")]
    UnsupportedCodec(VideoCodec),
    /// No hardware or platform video encoder is available on this target.
    #[error("video encoder is unavailable on this platform")]
    Unavailable,
    /// The input configuration or raw frame dimensions/buffer were invalid.
    #[error("invalid video encoder frame: {0}")]
    InvalidFrame(&'static str),
    /// The platform encoder rejected the configuration.
    #[error("video encoder configuration failed: {0}")]
    Configure(String),
    /// Encoding a frame or updating runtime parameters failed.
    #[error("video encoder failed: {0}")]
    Failed(String),
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) const ANNEX_B_START_CODE: [u8; 4] = [0x00, 0x00, 0x00, 0x01];

#[cfg(any(
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "windows",
    target_os = "linux",
))]
pub(super) fn validate_config(cfg: &EncoderConfig) -> Result<(), EncoderError> {
    if cfg.codec != VideoCodec::H264 {
        return Err(EncoderError::UnsupportedCodec(cfg.codec));
    }
    if cfg.width < 16
        || cfg.height < 16
        || !cfg.width.is_multiple_of(2)
        || !cfg.height.is_multiple_of(2)
    {
        return Err(EncoderError::InvalidFrame(
            "width and height must be even and at least 16",
        ));
    }
    if cfg.fps == 0 || cfg.bitrate_bps < 32_000 {
        return Err(EncoderError::InvalidFrame(
            "fps must be non-zero and bitrate must be at least 32000 bps",
        ));
    }
    Ok(())
}

#[cfg(any(
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "windows",
    target_os = "linux",
))]
pub(super) fn frame_as_nv12<'a>(
    cfg: &EncoderConfig,
    frame: &EncodeFrame<'a>,
    scratch: &'a mut Vec<u8>,
) -> Result<&'a [u8], EncoderError> {
    if frame.width != cfg.width || frame.height != cfg.height {
        return Err(EncoderError::InvalidFrame(
            "frame dimensions do not match encoder configuration",
        ));
    }
    let width = frame.width as usize;
    let height = frame.height as usize;
    let pixels = width.saturating_mul(height);
    let required = match frame.format {
        EncoderInputFormat::Nv12 => pixels + pixels / 2,
        EncoderInputFormat::Rgba8 => pixels.saturating_mul(4),
    };
    if frame.data.len() < required {
        return Err(EncoderError::InvalidFrame(
            "frame buffer is smaller than width * height for its pixel format",
        ));
    }
    match frame.format {
        EncoderInputFormat::Nv12 => Ok(frame.data),
        EncoderInputFormat::Rgba8 => {
            rgba8_to_nv12(frame.data, width, height, scratch);
            Ok(scratch.as_slice())
        }
    }
}

#[cfg(any(
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "windows",
    target_os = "linux",
))]
fn rgba8_to_nv12(rgba: &[u8], width: usize, height: usize, out: &mut Vec<u8>) {
    fn clamp_u8(value: i32) -> u8 {
        u8::try_from(value.clamp(0, 255)).unwrap_or(0)
    }

    let y_len = width * height;
    let uv_len = y_len / 2;
    out.resize(y_len + uv_len, 128);
    let (y_plane, uv_plane) = out.split_at_mut(y_len);

    for y in 0..height {
        let src_row = &rgba[y * width * 4..(y + 1) * width * 4];
        let y_row = &mut y_plane[y * width..(y + 1) * width];
        for (dst, px) in y_row.iter_mut().zip(src_row.as_chunks::<4>().0) {
            let r = i32::from(px[0]);
            let g = i32::from(px[1]);
            let b = i32::from(px[2]);
            let luma = (77 * r + 150 * g + 29 * b + 128) >> 8;
            *dst = clamp_u8(luma);
        }
    }

    let half_w = width / 2;
    let half_h = height / 2;
    for cy in 0..half_h {
        let row0 = &rgba[(cy * 2) * width * 4..(cy * 2 + 1) * width * 4];
        let row1 = &rgba[(cy * 2 + 1) * width * 4..(cy * 2 + 2) * width * 4];
        let uv_row = &mut uv_plane[cy * width..(cy + 1) * width];
        for cx in 0..half_w {
            let x0 = cx * 8;
            let x1 = x0 + 4;
            let r = (i32::from(row0[x0])
                + i32::from(row0[x1])
                + i32::from(row1[x0])
                + i32::from(row1[x1])
                + 2)
                >> 2;
            let g = (i32::from(row0[x0 + 1])
                + i32::from(row0[x1 + 1])
                + i32::from(row1[x0 + 1])
                + i32::from(row1[x1 + 1])
                + 2)
                >> 2;
            let b = (i32::from(row0[x0 + 2])
                + i32::from(row0[x1 + 2])
                + i32::from(row1[x0 + 2])
                + i32::from(row1[x1 + 2])
                + 2)
                >> 2;
            let u = ((-43 * r - 84 * g + 127 * b + 128) >> 8) + 128;
            let v = ((127 * r - 106 * g - 21 * b + 128) >> 8) + 128;
            uv_row[cx * 2] = clamp_u8(u);
            uv_row[cx * 2 + 1] = clamp_u8(v);
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) fn avcc_to_annex_b(avcc: &[u8], nal_length_size: usize, out: &mut Vec<u8>) {
    let mut pos = 0usize;
    let len_bytes = nal_length_size.clamp(1, 4);
    while pos + len_bytes <= avcc.len() {
        let mut nal_len = 0usize;
        for &b in &avcc[pos..pos + len_bytes] {
            nal_len = (nal_len << 8) | usize::from(b);
        }
        pos += len_bytes;
        if nal_len == 0 || pos + nal_len > avcc.len() {
            break;
        }
        out.extend_from_slice(&ANNEX_B_START_CODE);
        out.extend_from_slice(&avcc[pos..pos + nal_len]);
        pos += nal_len;
    }
}

#[cfg(any(target_os = "android", target_os = "windows"))]
pub(super) fn has_h264_sps(annex_b: &[u8]) -> bool {
    let mut i = 0usize;
    while i + 4 < annex_b.len() {
        let header_idx = if annex_b[i] == 0 && annex_b[i + 1] == 0 && annex_b[i + 2] == 1 {
            Some(i + 3)
        } else if i + 4 < annex_b.len()
            && annex_b[i] == 0
            && annex_b[i + 1] == 0
            && annex_b[i + 2] == 0
            && annex_b[i + 3] == 1
        {
            Some(i + 4)
        } else {
            None
        };
        if let Some(idx) = header_idx {
            if let Some(&nal) = annex_b.get(idx)
                && (nal & 0x1F) == 7
            {
                return true;
            }
            i = idx + 1;
        } else {
            i += 1;
        }
    }
    false
}
