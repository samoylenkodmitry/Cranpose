use super::*;
use crate::camera::{CameraFrame, FrameFormat};

fn render_luma(matrix: &QrMatrix, scale: usize, quiet: usize) -> (u32, u32, Vec<u8>) {
    let side = (matrix.size() + quiet * 2) * scale;
    let padded = if side.is_multiple_of(2) {
        side
    } else {
        side + 1
    };
    let mut luma = vec![255u8; padded * padded];
    for my in 0..matrix.size() {
        for mx in 0..matrix.size() {
            if !matrix.is_dark(mx, my) {
                continue;
            }
            let oy = (my + quiet) * scale;
            let ox = (mx + quiet) * scale;
            for dy in 0..scale {
                for dx in 0..scale {
                    luma[(oy + dy) * padded + (ox + dx)] = 0;
                }
            }
        }
    }
    (padded as u32, padded as u32, luma)
}

#[test]
fn encode_and_scan_round_trips_across_nv12_rgb8_and_rgba8_camera_frames() {
    let payload = "tg://login?token=AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA";
    let matrix = QrMatrix::encode(payload.as_bytes()).expect("version 4 QR matrix");
    let (w, h, luma) = render_luma(&matrix, 4, 4);

    // 1. Direct luma decoding.
    let direct = decode_qr_luma(w, h, &luma);
    assert_eq!(direct.len(), 1);
    assert_eq!(direct[0].payload, payload);
    assert_eq!(direct[0].bytes, payload.as_bytes());
    assert!(direct[0].version >= 1);

    // 2. NV12 camera frame (mobile camera native format — zero-copy Y plane).
    let mut nv12 = luma.clone();
    nv12.resize(luma.len() + luma.len() / 2, 128);
    let nv12_frame =
        CameraFrame::new(w, h, FrameFormat::Nv12, 90, 1, nv12).expect("valid nv12 frame");
    let nv12_codes = scan_camera_frame(&nv12_frame);
    assert_eq!(nv12_codes.len(), 1);
    assert_eq!(nv12_codes[0].payload, payload);

    // 3. RGB8 camera frame (desktop webcam format).
    let mut rgb = Vec::with_capacity(luma.len() * 3);
    for &y in &luma {
        rgb.extend_from_slice(&[y, y, y]);
    }
    let rgb_frame =
        CameraFrame::new(w, h, FrameFormat::Rgb8, 180, 2, rgb).expect("valid rgb8 frame");
    let rgb_codes = scan_camera_frame(&rgb_frame);
    assert_eq!(rgb_codes.len(), 1);
    assert_eq!(rgb_codes[0].payload, payload);

    // 4. RGBA8 camera frame.
    let mut rgba = Vec::with_capacity(luma.len() * 4);
    for &y in &luma {
        rgba.extend_from_slice(&[y, y, y, 255]);
    }
    let rgba_frame =
        CameraFrame::new(w, h, FrameFormat::Rgba8, 270, 3, rgba).expect("valid rgba8 frame");
    let rgba_codes = scan_camera_frame(&rgba_frame);
    assert_eq!(rgba_codes.len(), 1);
    assert_eq!(rgba_codes[0].payload, payload);
}

#[test]
fn blank_and_malformed_buffers_return_empty_without_panicking() {
    assert!(decode_qr_luma(0, 0, &[]).is_empty());
    assert!(decode_qr_luma(64, 64, &[255; 10]).is_empty());
    assert!(decode_qr_rgb(64, 64, &[255; 10]).is_empty());
    assert!(decode_qr_rgba(64, 64, &[255; 10]).is_empty());
    assert!(decode_qr_luma(64, 64, &[255; 64 * 64]).is_empty());
    assert!(QrMatrix::encode(&[b'x'; 200]).is_none());
}
