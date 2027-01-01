use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use cranpose_core::{EventStream, rememberEventStream};

use crate::camera::{CameraFrame, FrameFormat, observe_camera_frames};

/// One decoded QR code symbol found in an image buffer or live camera frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrCode {
    /// Decoded UTF-8 payload string (lossy UTF-8 fallback when raw binary bytes were encoded).
    pub payload: String,
    /// Raw decoded payload bytes.
    pub bytes: Vec<u8>,
    /// Four corner pixel coordinates `(x, y)` in source-image space:
    /// `[top_left, top_right, bottom_right, bottom_left]`.
    pub bounds: [(i32, i32); 4],
    /// QR symbol version (`1..=40`).
    pub version: usize,
}

fn decode_from_greyscale<F>(w: usize, h: usize, fill: F) -> Vec<QrCode>
where
    F: FnMut(usize, usize) -> u8,
{
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, fill);
    let grids = img.detect_grids();
    let mut results = Vec::with_capacity(grids.len());
    for grid in grids {
        let mut bytes = Vec::new();
        if let Ok(meta) = grid.decode_to(&mut bytes) {
            let payload = String::from_utf8(bytes.clone())
                .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned());
            let bounds = grid.bounds.map(|pt| (pt.x, pt.y));
            results.push(QrCode {
                payload,
                bytes,
                bounds,
                version: meta.version.0,
            });
        }
    }
    results
}

fn rgb_luma(r: u8, g: u8, b: u8) -> u8 {
    ((77u32 * u32::from(r) + 150u32 * u32::from(g) + 29u32 * u32::from(b)) >> 8) as u8
}

/// Decodes every QR code found in an 8-bit grayscale (`Y`) image buffer.
///
/// Returns an empty list if dimensions are zero or `luma` is shorter than `width * height`.
#[must_use]
pub fn decode_qr_luma(width: u32, height: u32, luma: &[u8]) -> Vec<QrCode> {
    let (w, h) = (width as usize, height as usize);
    let Some(needed) = w.checked_mul(h) else {
        return Vec::new();
    };
    if needed == 0 || luma.len() < needed {
        return Vec::new();
    }
    let plane = &luma[..needed];
    decode_from_greyscale(w, h, |x, y| plane.get(y * w + x).copied().unwrap_or(255))
}

/// Decodes every QR code found in a tightly packed RGB8 image buffer without allocating an
/// intermediate luma image.
#[must_use]
pub fn decode_qr_rgb(width: u32, height: u32, rgb: &[u8]) -> Vec<QrCode> {
    let (w, h) = (width as usize, height as usize);
    let Some(needed) = w.checked_mul(h).and_then(|px| px.checked_mul(3)) else {
        return Vec::new();
    };
    if needed == 0 || rgb.len() < needed {
        return Vec::new();
    }
    let pixels = &rgb[..needed];
    decode_from_greyscale(w, h, |x, y| {
        let base = (y * w + x) * 3;
        match pixels.get(base..base + 3) {
            Some(&[r, g, b]) => rgb_luma(r, g, b),
            _ => 255,
        }
    })
}

/// Decodes every QR code found in a tightly packed RGBA8 image buffer without allocating an
/// intermediate luma image.
#[must_use]
pub fn decode_qr_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<QrCode> {
    let (w, h) = (width as usize, height as usize);
    let Some(needed) = w.checked_mul(h).and_then(|px| px.checked_mul(4)) else {
        return Vec::new();
    };
    if needed == 0 || rgba.len() < needed {
        return Vec::new();
    }
    let pixels = &rgba[..needed];
    decode_from_greyscale(w, h, |x, y| {
        let base = (y * w + x) * 4;
        match pixels.get(base..base + 4) {
            Some(&[r, g, b, _]) => rgb_luma(r, g, b),
            _ => 255,
        }
    })
}

/// Scans a live [`CameraFrame`] for QR codes in its native pixel format.
///
/// For [`FrameFormat::Nv12`] (mobile cameras), this reads the leading luma (`Y`) plane directly
/// with zero color conversion or copying. QR finder patterns are rotation-invariant, so no
/// quarter-turn rotation pass is needed before decoding.
#[must_use]
pub fn scan_camera_frame(frame: &CameraFrame) -> Vec<QrCode> {
    match frame.format {
        FrameFormat::Nv12 => decode_qr_luma(frame.width, frame.height, &frame.bytes),
        FrameFormat::Rgb8 => decode_qr_rgb(frame.width, frame.height, &frame.bytes),
        FrameFormat::Rgba8 => decode_qr_rgba(frame.width, frame.height, &frame.bytes),
    }
}

/// Observes the active camera session and emits decoded [`QrCode`] symbols as an [`EventStream`].
///
/// Analysis is non-accumulating: if a new camera frame arrives while a previous frame is still
/// being decoded, the overlapping frame is skipped rather than queued.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberCameraQrCodes() -> EventStream<QrCode> {
    rememberEventStream((), |sender| {
        let scanning = Arc::new(AtomicBool::new(false));
        observe_camera_frames(move |frame| {
            if scanning
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                return;
            }
            let codes = scan_camera_frame(&frame);
            scanning.store(false, Ordering::Release);
            for code in codes {
                sender.send(code);
            }
        })
    })
}
