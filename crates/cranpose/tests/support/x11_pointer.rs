// Moves and presses the pointer of an X server.

#![cfg(target_os = "linux")]

use std::{fmt::Display, time::Instant};

use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{MOTION_NOTIFY_EVENT, Window},
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use super::x11_probe::{self, POLL_STEP, TIMEOUT};

pub(crate) fn failed(what: &str) -> impl Fn(&dyn Display) -> String {
    move |error| format!("{what}: {error}")
}

pub(crate) fn wait_until(what: &str, holds: impl Fn() -> bool) -> Result<(), String> {
    let deadline = Instant::now() + TIMEOUT;
    while !holds() {
        if Instant::now() >= deadline {
            return Err(format!("timed out: {what}"));
        }
        x11_probe::pause(POLL_STEP);
    }
    Ok(())
}

pub(crate) fn fake(
    conn: &RustConnection,
    root: Window,
    event: u8,
    at: (i16, i16),
) -> Result<(), String> {
    let button = u8::from(event != MOTION_NOTIFY_EVENT);
    conn.xtest_fake_input(event, button, x11rb::CURRENT_TIME, root, at.0, at.1, 0)
        .map_err(|e| failed("xtest")(&e))?;
    conn.flush().map_err(|e| failed("flush")(&e))
}
