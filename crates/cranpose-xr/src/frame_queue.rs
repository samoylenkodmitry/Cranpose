//! The decoded frames of a streamed scene that wait to be shown.
//!
//! The host stamps each frame with the time at which its picture should reach the display. At each
//! frame of the headset the queue gives the frame whose stamp lies closest to the display time of
//! the frame being submitted. A frame that no stamp describes follows the rule of a stream with no
//! stamps: the newest frame wins.

use std::{collections::VecDeque, time::Duration};

use crate::StreamCounts;

// The frames that wait. Each holds an image of the decoder, which also keeps the frame shown last
// and writes the next picture, so the decoder's `depth` must exceed this by 2.
pub(crate) const QUEUE_FRAMES: usize = 3;

// Consecutive repeat ticks kept on the swapchain draw cadence before an idle stream stops
// redrawing. Three repeats cover active frame rates down to 30 fps on a 120 Hz headset while
// dropping GPU cost to zero once the stream pauses.
const MAX_PACE_REPEATS: u32 = 3;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FrameChoice<T> {
    // A newly selected frame to draw into the eye swapchains.
    Show(T),
    // No newer frame is closer than the shown one, and the stream is still inside an active repeat
    // gap where redrawing the shown picture keeps headset Phase Sync pacing uniform.
    PaceRepeat,
    // Keep the previously submitted swapchain image without redrawing.
    Keep,
}

struct Waiting<T> {
    frame: T,
    target: Option<Duration>,
}

pub(crate) struct FrameQueue<T> {
    // In the order in which the frames came out of the decoder, oldest first
    waiting: VecDeque<Waiting<T>>,
    // The frame shown last, which the compositor repeats while no waiting frame is closer. Its
    // target is `None` for a frame with no stamp.
    shown: Option<Option<Duration>>,
    repeat_streak: u32,
    counts: StreamCounts,
}

impl<T> FrameQueue<T> {
    pub(crate) fn new() -> Self {
        Self {
            waiting: VecDeque::with_capacity(QUEUE_FRAMES),
            shown: None,
            repeat_streak: 0,
            counts: StreamCounts::default(),
        }
    }

    pub(crate) fn counts(&self) -> StreamCounts {
        self.counts
    }

    // Adds a frame that came out of the decoder. A full queue drops its oldest frame.
    pub(crate) fn push(&mut self, frame: T, target: Option<Duration>) {
        drop(self.push_evicting(frame, target));
    }

    // Adds a frame and returns any oldest frame evicted because the queue was full.
    pub(crate) fn push_evicting(&mut self, frame: T, target: Option<Duration>) -> Option<T> {
        let evicted = if self.waiting.len() == QUEUE_FRAMES {
            self.waiting.pop_front().map(|waiting| {
                self.counts.skipped += 1;
                waiting.frame
            })
        } else {
            None
        };
        self.waiting.push_back(Waiting { frame, target });
        evicted
    }

    // Counts a frame that never reached the queue and that the caller dropped: its views were
    // refused, or no layer shows it.
    pub(crate) fn skipped(&mut self) {
        self.counts.skipped += 1;
    }

    // Drops every waiting frame, while the runtime shows none of the app's layers.
    pub(crate) fn clear(&mut self) {
        self.clear_dropping(|_| {});
    }

    // Drops every waiting frame, forwarding each removed frame to `on_drop`.
    pub(crate) fn clear_dropping(&mut self, mut on_drop: impl FnMut(T)) {
        for waiting in self.waiting.drain(..) {
            self.counts.skipped += 1;
            on_drop(waiting.frame);
        }
        // Do not redraw a pre-pause frame until a fresh frame is shown again.
        self.repeat_streak = MAX_PACE_REPEATS;
    }

    // The frame action to take at `display_time`. Frames that came before a chosen frame are
    // dropped, so the picture never goes back.
    pub(crate) fn choose(&mut self, display_time: Duration) -> FrameChoice<T> {
        self.choose_dropping(display_time, |_| {})
    }

    // Like `choose`, passing each skipped earlier frame to `on_drop`.
    pub(crate) fn choose_dropping(
        &mut self,
        display_time: Duration,
        mut on_drop: impl FnMut(T),
    ) -> FrameChoice<T> {
        let Some(index) = self.closest(display_time) else {
            if self.shown.is_some() {
                self.counts.repeated += 1;
                self.repeat_streak = self.repeat_streak.saturating_add(1);
                if self.repeat_streak <= MAX_PACE_REPEATS {
                    return FrameChoice::PaceRepeat;
                }
            }
            return FrameChoice::Keep;
        };
        for waiting in self.waiting.drain(..index) {
            self.counts.skipped += 1;
            on_drop(waiting.frame);
        }
        let Some(chosen) = self.waiting.pop_front() else {
            return FrameChoice::Keep;
        };
        self.shown = Some(chosen.target);
        self.repeat_streak = 0;
        self.counts.shown += 1;
        FrameChoice::Show(chosen.frame)
    }

    // The index of the waiting frame to show, or `None` when the frame shown last is closer or
    // none waits.
    fn closest(&self, display_time: Duration) -> Option<usize> {
        let newest = self.waiting.len().checked_sub(1)?;
        if self.waiting.iter().any(|waiting| waiting.target.is_none()) {
            return Some(newest);
        }
        // A full queue means that the decoder is ahead of the display, so the frame shown last
        // no longer competes. Otherwise a host whose stamps run far ahead would freeze the
        // picture until the display time reached them.
        let mut best_gap = match self.shown {
            Some(Some(target)) if self.waiting.len() < QUEUE_FRAMES => {
                Some(target.abs_diff(display_time))
            }
            _ => None,
        };
        let mut best = None;
        for (index, waiting) in self.waiting.iter().enumerate() {
            let gap = waiting.target?.abs_diff(display_time);
            // A tie goes to the later frame
            if best_gap.is_none_or(|best| gap <= best) {
                best_gap = Some(gap);
                best = Some(index);
            }
        }
        best
    }
}

#[cfg(test)]
#[path = "tests/frame_queue_tests.rs"]
mod tests;
