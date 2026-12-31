// The colors that an X server shows.

#![cfg(target_os = "linux")]

use std::time::Instant;

use x11rb::{
    protocol::xproto::{ConnectionExt as _, ImageFormat, Window},
    rust_connection::RustConnection,
};

use super::x11_probe::{self, POLL_STEP, TIMEOUT};

fn pixel(conn: &RustConnection, root: Window, (x, y): (i16, i16)) -> Result<u32, String> {
    let image = conn
        .get_image(ImageFormat::Z_PIXMAP, root, x, y, 1, 1, !0)
        .map_err(|e| format!("get_image: {e}"))?
        .reply()
        .map_err(|e| format!("get_image reply: {e}"))?;
    let bytes = image.data.first_chunk::<4>().ok_or("a pixel of 32 bits")?;
    Ok(u32::from_ne_bytes(*bytes) & 0x00ff_ffff)
}

pub(crate) fn wait_for(
    conn: &RustConnection,
    (root, at): (Window, (i16, i16)),
    what: &str,
    wanted: impl Fn(u32) -> bool,
) -> Result<u32, String> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let shown = pixel(conn, root, at)?;
        if wanted(shown) {
            return Ok(shown);
        }
        if Instant::now() >= deadline {
            return Err(format!("{what}: the screen shows {shown:06x} at {at:?}"));
        }
        x11_probe::pause(POLL_STEP);
    }
}
