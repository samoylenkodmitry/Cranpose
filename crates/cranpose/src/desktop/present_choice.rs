//! Where the primary window presents. Inline the loop composes, draws and
//! presents each frame, so a frame takes the loop's whole frame work; when
//! that work outlasts the display's interval, the window shows fewer frames
//! than the display. On the present thread the loop composes the next frame
//! while the thread draws the last one. The thread costs a hand-off a frame,
//! so the window takes it only while the loop's work outlasts the interval
//! and leaves it once the work fits the interval with room to spare.

use std::time::{Duration, Instant};

use crate::present_thread_setting::PresentThreadSetting;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PresentMode {
    Inline,
    Thread,
}

// What drives a window's frames: no display for a headless window, a robot
// test, or the user.
#[derive(Clone, Copy)]
pub(super) enum FrameDriver {
    Headless,
    Robot,
    User,
}

#[derive(Clone, Copy)]
enum Policy {
    Measured,
    Fixed(PresentMode),
}

// The window takes the thread when its work runs past this share of the
// display interval, and leaves it under the lower share: between the two
// it stays where it is.
const TAKE_THREAD_AT: f64 = 1.1;
const LEAVE_THREAD_AT: f64 = 0.8;
// How long a mode stays before the window weighs a change, so a switch's
// own first frames, a short burst of work and work that sits at either
// share decide nothing.
const MIN_DWELL: Duration = Duration::from_secs(2);
// The weight of a frame in the running mean of the work.
const WORK_WEIGHT: f64 = 1.0 / 16.0;

pub(super) struct PresentChoice {
    policy: Policy,
    work_ms: f64,
    frames: u32,
    since: Instant,
}

impl PresentChoice {
    // `CRANPOSE_PRESENT_THREAD` pins the thread or the loop, or asks for the
    // measured choice; unset, the work decides, and a robot run presents
    // inline. A headless window presents inline.
    pub(super) fn new(driver: FrameDriver) -> Self {
        let policy = match (driver, PresentThreadSetting::read()) {
            (FrameDriver::Headless, _)
            | (_, Some(PresentThreadSetting::Inline))
            | (FrameDriver::Robot, None) => Policy::Fixed(PresentMode::Inline),
            (_, Some(PresentThreadSetting::Thread)) => Policy::Fixed(PresentMode::Thread),
            (_, Some(PresentThreadSetting::Auto)) | (FrameDriver::User, None) => Policy::Measured,
        };
        Self {
            policy,
            work_ms: 0.0,
            frames: 0,
            since: Instant::now(),
        }
    }

    // The mode a window starts in.
    pub(super) fn start(&self) -> PresentMode {
        self.pinned().unwrap_or(PresentMode::Inline)
    }

    // The mode the setting pins, if it pins one.
    pub(super) fn pinned(&self) -> Option<PresentMode> {
        match self.policy {
            Policy::Fixed(mode) => Some(mode),
            Policy::Measured => None,
        }
    }

    // Notes the work of a frame presented by `now`, as the loop would do it
    // inline, the display showing a frame each `interval`, while the frames
    // go to `heading`. Returns the mode the work asks for when it is not
    // that one.
    pub(super) fn note(
        &mut self,
        (work, now): (Duration, Instant),
        interval: Duration,
        heading: PresentMode,
    ) -> Option<PresentMode> {
        let work_ms = work.as_secs_f64() * 1000.0;
        self.work_ms = if self.frames == 0 {
            work_ms
        } else {
            self.work_ms + (work_ms - self.work_ms) * WORK_WEIGHT
        };
        self.frames = self.frames.saturating_add(1);
        if matches!(self.policy, Policy::Fixed(_))
            || now.saturating_duration_since(self.since) < MIN_DWELL
        {
            return None;
        }
        let interval_ms = interval.as_secs_f64() * 1000.0;
        let next = match heading {
            PresentMode::Inline if self.work_ms > interval_ms * TAKE_THREAD_AT => {
                PresentMode::Thread
            }
            PresentMode::Thread if self.work_ms < interval_ms * LEAVE_THREAD_AT => {
                PresentMode::Inline
            }
            _ => return None,
        };
        log::info!(
            "[present-thread] work {:.2} ms a frame, display interval {interval_ms:.2} ms: {next:?}",
            self.work_ms
        );
        Some(next)
    }

    // Starts the wait before the next change anew, as the frames moved or
    // a move was dropped.
    pub(super) fn restart(&mut self, now: Instant) {
        self.frames = 0;
        self.since = now;
    }
}

#[cfg(test)]
#[path = "tests/present_choice_tests.rs"]
mod tests;
