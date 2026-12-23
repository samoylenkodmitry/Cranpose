use std::cell::Cell;

use web_time::{Duration, Instant};

pub(crate) const BLINK_INTERVAL_MS: u64 = 500;

pub(crate) struct CursorAnimationState {
    cursor_alpha: Cell<f32>,
    next_blink_time: Cell<Option<Instant>>,
    // The field selects some of its text and draws no caret.
    selecting: Cell<bool>,
}

impl CursorAnimationState {
    pub(crate) const BLINK_INTERVAL: Duration = Duration::from_millis(BLINK_INTERVAL_MS);

    pub(crate) const fn new() -> Self {
        Self {
            cursor_alpha: Cell::new(1.0),
            next_blink_time: Cell::new(None),
            selecting: Cell::new(false),
        }
    }

    // Advances the blink at `now`; a flip draws the focused field's caret
    // again.
    pub(crate) fn tick_blink(&self, now: Instant) -> bool {
        let flipped = self.tick(now);
        if flipped {
            invalidate_focused_caret();
        }
        flipped
    }

    pub(crate) fn start(&self) -> bool {
        let flipped = !self.is_visible();
        self.selecting.set(false);
        self.cursor_alpha.set(1.0);
        self.next_blink_time
            .set(Some(Instant::now() + Self::BLINK_INTERVAL));
        flipped
    }

    pub(crate) fn stop(&self) -> bool {
        let flipped = !self.is_visible();
        self.cursor_alpha.set(1.0);
        self.next_blink_time.set(None);
        flipped
    }

    // Tells whether the focused field draws its caret now. A field that selects
    // text asks for no frame, and the caret comes back lit.
    pub(crate) fn draws_caret(&self, selecting: bool) -> bool {
        if self.selecting.replace(selecting) && !selecting && self.next_blink_time.get().is_some() {
            self.start();
        }
        !selecting && self.is_visible()
    }

    #[cfg(test)]
    pub(crate) fn is_active(&self) -> bool {
        self.next_blink_time.get().is_some()
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.cursor_alpha.get() > 0.5
    }

    pub(crate) fn tick(&self, now: Instant) -> bool {
        if let Some(next) = self.next_blink_time()
            && now >= next
        {
            let new_alpha = if self.cursor_alpha.get() > 0.5 {
                0.0
            } else {
                1.0
            };
            self.cursor_alpha.set(new_alpha);
            self.next_blink_time.set(Some(now + Self::BLINK_INTERVAL));
            return true;
        }
        false
    }

    pub(crate) fn next_blink_time(&self) -> Option<Instant> {
        self.next_blink_time.get().filter(|_| !self.selecting.get())
    }
}

/// Starts the active context's cursor blink animation.
/// Called when a text field gains focus.
pub fn start_cursor_blink() {
    if crate::render_state::with_cursor_animation(CursorAnimationState::start) {
        invalidate_focused_caret();
    }
}

/// Stops the active context's cursor blink animation.
/// Called when no text field is focused.
pub fn stop_cursor_blink() {
    if crate::render_state::with_cursor_animation(CursorAnimationState::stop) {
        invalidate_focused_caret();
    }
}

fn invalidate_focused_caret() {
    if let Some(node_id) = crate::text_field_focus::focused_field_node() {
        crate::schedule_draw_repass(node_id);
    }
    crate::request_render_invalidation();
}

/// Resets cursor to visible and restarts the blink timer.
/// Call this on any input (key press, paste) so cursor stays visible while typing.
#[inline]
pub fn reset_cursor_blink() {
    start_cursor_blink();
}

pub(crate) fn suspend_cursor_blink() {
    if crate::render_state::with_cursor_animation(CursorAnimationState::stop) {
        invalidate_focused_caret();
    }
}

pub(crate) fn draws_caret(selecting: bool) -> bool {
    crate::render_state::with_cursor_animation(|animation| animation.draws_caret(selecting))
}

/// Returns whether the cursor should be visible right now.
pub fn is_cursor_visible() -> bool {
    crate::render_state::with_cursor_animation(CursorAnimationState::is_visible)
}

/// Advances the cursor blink state if needed.
/// Returns `true` if a redraw is needed. A transition schedules a scoped
/// draw repass on the focused field, so the caller only has to run the
/// ordinary dirty-node paths — no whole-scene work.
pub fn tick_cursor_blink() -> bool {
    crate::render_state::require_current_app_context("cursor animation access").tick_cursor_blink()
}

#[cfg(test)]
pub(crate) fn tick_cursor_blink_at(now: Instant) -> bool {
    crate::render_state::require_current_app_context("cursor animation access")
        .cursor_animation
        .tick_blink(now)
}

/// Returns the next cursor blink transition time, if any.
/// Use this for `WaitUntil` scheduling in the event loop.
pub fn next_cursor_blink_time() -> Option<Instant> {
    crate::render_state::with_cursor_animation(CursorAnimationState::next_blink_time)
}

#[cfg(test)]
#[path = "tests/cursor_animation_tests.rs"]
mod tests;
