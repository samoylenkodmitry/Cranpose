//! Rune runs a screen's `poll` more often than it draws: before the window
//! shows, and a few thousand times a second while its first frames take long
//! to draw. A screen moves on to its next frame only once Rune drew a frame
//! since it last moved on, so each frame it counts is one the window drew.

use std::sync::atomic::{AtomicU64, Ordering};

static DRAWN: AtomicU64 = AtomicU64::new(0);

// Counts a frame Rune drew: `App::on_frame_drawn` calls it.
pub(crate) fn count() {
    DRAWN.fetch_add(1, Ordering::Relaxed);
}

// The frames Rune had drawn when the screen last moved on.
#[derive(Default)]
pub(crate) struct DrawnFrames {
    moved_on_at: u64,
}

impl DrawnFrames {
    // Whether the screen may move on: Rune drew a frame since it last did.
    pub(crate) fn next(&mut self) -> bool {
        let drawn = DRAWN.load(Ordering::Relaxed);
        if drawn == self.moved_on_at {
            return false;
        }
        self.moved_on_at = drawn;
        true
    }
}
