//! Keeps every thread out of the VA-API driver while the process exits.
//!
//! A driver frees its global state in exit handlers. A player closes on a thread of its own, so a
//! process can exit while that thread is still inside the driver.
#![expect(
    unsafe_code,
    reason = "libc::atexit registers a callback of the C library"
)]

use std::{mem, sync::Once, time::Duration};

use parking_lot::{RwLock, RwLockReadGuard};

// A driver call that hangs may not hang the exit as well.
const LAST_CALL_LIMIT: Duration = Duration::from_secs(1);

static DRIVER: RwLock<()> = RwLock::new(());

// Held around every use of the driver. Uses nest, for example where a decoded frame replaces a
// queued one, hence the recursive lock. Never returns once the process exits.
pub(super) fn enter_driver() -> RwLockReadGuard<'static, ()> {
    DRIVER.read_recursive()
}

// Exit handlers run in the reverse of the order in which they were registered. So this one must be
// registered after those of the driver, which registers some when it loads and more when it creates
// its first decoding context.
pub(super) fn close_driver_at_exit() {
    static CLOSED: Once = Once::new();
    extern "C" fn close() {
        CLOSED.call_once(|| mem::forget(DRIVER.try_write_for(LAST_CALL_LIMIT)));
    }
    // SAFETY: `close` is a function without arguments that never unwinds.
    if unsafe { libc::atexit(close) } != 0 {
        log::warn!("no exit handler for the VA-API driver");
    }
}
