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
    mode: PresentMode,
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
        let mode = match policy {
            Policy::Fixed(mode) => mode,
            Policy::Measured => PresentMode::Inline,
        };
        Self {
            policy,
            mode,
            work_ms: 0.0,
            frames: 0,
            since: Instant::now(),
        }
    }

    // The mode the setting pins, if it pins one.
    pub(super) fn pinned(&self) -> Option<PresentMode> {
        match self.policy {
            Policy::Fixed(mode) => Some(mode),
            Policy::Measured => None,
        }
    }

    pub(super) fn mode(&self) -> PresentMode {
        self.mode
    }

    // Notes a presented frame's work as the loop would do it inline, the
    // display showing a frame each `interval`. Returns the mode to switch to.
    pub(super) fn note(&mut self, work: Duration, interval: Duration) -> Option<PresentMode> {
        let work_ms = work.as_secs_f64() * 1000.0;
        self.work_ms = if self.frames == 0 {
            work_ms
        } else {
            self.work_ms + (work_ms - self.work_ms) * WORK_WEIGHT
        };
        self.frames = self.frames.saturating_add(1);
        if matches!(self.policy, Policy::Fixed(_)) || self.since.elapsed() < MIN_DWELL {
            return None;
        }
        let interval_ms = interval.as_secs_f64() * 1000.0;
        let next = match self.mode {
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

    pub(super) fn switched(&mut self, mode: PresentMode) {
        self.mode = mode;
        self.frames = 0;
        self.since = Instant::now();
    }
}
