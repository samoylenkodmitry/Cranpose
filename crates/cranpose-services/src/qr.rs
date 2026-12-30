//! Pure-Rust QR code encoding and live camera frame scanning across all Cranpose platforms.

mod encode;
mod scan;

pub use encode::QrMatrix;
pub use scan::{
    QrCode, decode_qr_luma, decode_qr_rgb, decode_qr_rgba, rememberCameraQrCodes, scan_camera_frame,
};

#[cfg(test)]
#[path = "qr/tests/qr_tests.rs"]
mod tests;
