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

// The window takes the thread when its CPU work fills almost the whole display
// interval (leaving too little room for acquire and present inline), and leaves
// it under the lower share: between the two it stays where it is.
const TAKE_THREAD_AT: f64 = 0.95;
const LEAVE_THREAD_AT: f64 = 0.75;
// How long a newly opened window watches steady frames past Frame 0 before
// taking the present thread, so heavy launches switch quickly while slow
// startup frames and sparse updates stay inline.
const LAUNCH_TAKE_DWELL: Duration = Duration::from_millis(200);
const MIN_LAUNCH_FRAMES: u32 = 8;
// Consecutive back-to-back over-budget frames past Frame 0 that prove a
// launch saturates the display inline without waiting out `LAUNCH_TAKE_DWELL`.
const LAUNCH_HEAVY_STREAK: u32 = 4;
// How long a mode stays after a move or a cancelled move before weighing
// another change, so a switch's own first frames and work near either share
// decide nothing.
const SWITCH_DWELL: Duration = Duration::from_secs(2);
// Cap each frame's share of the display interval fed into the running mean so
// one startup or upload spike cannot dominate dozens of light frames.
const MAX_SAMPLE_SHARE: f64 = 2.0;
// The weight of a frame in the running mean of the work.
const WORK_WEIGHT: f64 = 1.0 / 16.0;

#[derive(Clone, Copy)]
enum Dwell {
    Launch {
        since: Option<Instant>,
        last: Option<Instant>,
        heavy_streak: u32,
    },
    Settled {
        since: Instant,
    },
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum DwellVerdict {
    Wait,
    Settled,
    FastLaunchTake,
}

impl Dwell {
    fn step(
        &mut self,
        (work, now): (Duration, Instant),
        interval: Duration,
        frames: u32,
        heading: PresentMode,
    ) -> DwellVerdict {
        let over_budget = work.as_secs_f64() > interval.as_secs_f64() * TAKE_THREAD_AT;
        match self {
            Self::Launch {
                since: Some(since),
                last,
                heavy_streak,
            } => {
                let max_gap = work.saturating_add(interval.saturating_mul(2));
                let back_to_back =
                    last.is_none_or(|prev| now.saturating_duration_since(prev) <= max_gap);
                *heavy_streak = if !over_budget {
                    0
                } else if *heavy_streak == 0 || back_to_back {
                    heavy_streak.saturating_add(1)
                } else {
                    1
                };
                *last = Some(now);
                if heading == PresentMode::Inline && *heavy_streak >= LAUNCH_HEAVY_STREAK {
                    return DwellVerdict::FastLaunchTake;
                }
                if frames >= MIN_LAUNCH_FRAMES
                    && now.saturating_duration_since(*since) >= LAUNCH_TAKE_DWELL
                {
                    DwellVerdict::Settled
                } else {
                    DwellVerdict::Wait
                }
            }
            Self::Launch { since: None, .. } => DwellVerdict::Wait,
            Self::Settled { since } => {
                if now.saturating_duration_since(*since) >= SWITCH_DWELL {
                    DwellVerdict::Settled
                } else {
                    DwellVerdict::Wait
                }
            }
        }
    }
}

pub(super) struct PresentChoice {
    policy: Policy,
    work_ms: f64,
    frames: u32,
    dwell: Dwell,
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
            dwell: Dwell::Launch {
                since: None,
                last: None,
                heavy_streak: 0,
            },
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
        if matches!(self.policy, Policy::Fixed(_)) {
            return None;
        }
        // Frame 0 carries first-launch composition, shader and atlas setup;
        // anchor the launch clock here and exclude it from steady work.
        if matches!(self.dwell, Dwell::Launch { since: None, .. }) {
            self.dwell = Dwell::Launch {
                since: Some(now),
                last: Some(now),
                heavy_streak: 0,
            };
            return None;
        }
        let interval_ms = interval.as_secs_f64() * 1000.0;
        let sample_ms = (work.as_secs_f64() * 1000.0).min(interval_ms * MAX_SAMPLE_SHARE);
        self.work_ms = if self.frames == 0 {
            sample_ms
        } else {
            self.work_ms + (sample_ms - self.work_ms) * WORK_WEIGHT
        };
        self.frames = self.frames.saturating_add(1);
        let verdict = self.dwell.step((work, now), interval, self.frames, heading);
        let next = match (verdict, heading) {
            (DwellVerdict::FastLaunchTake, PresentMode::Inline) => PresentMode::Thread,
            (DwellVerdict::Settled, PresentMode::Inline)
                if self.work_ms > interval_ms * TAKE_THREAD_AT =>
            {
                PresentMode::Thread
            }
            (DwellVerdict::Settled, PresentMode::Thread)
                if self.work_ms < interval_ms * LEAVE_THREAD_AT =>
            {
                PresentMode::Inline
            }
            _ => return None,
        };
        let reported_ms = match verdict {
            DwellVerdict::FastLaunchTake => self.work_ms.max(sample_ms),
            DwellVerdict::Settled | DwellVerdict::Wait => self.work_ms,
        };
        log::info!(
            "[present-thread] work {reported_ms:.2} ms a frame, display interval {interval_ms:.2} ms: {next:?}",
        );
        Some(next)
    }

    // Starts the wait before the next change anew, as the frames moved or
    // a move was dropped.
    pub(super) fn restart(&mut self, now: Instant) {
        self.frames = 0;
        self.dwell = Dwell::Settled { since: now };
    }
}

#[cfg(test)]
#[path = "tests/present_choice_tests.rs"]
mod tests;
