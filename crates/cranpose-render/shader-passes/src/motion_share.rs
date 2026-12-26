//! The size of the bands that the GPU paints between the frames of a page in motion.

use std::time::Duration;

// For how long the bands may be late before they get smaller. A phone raises the
// clock of a GPU that is never without work, and the page gets refreshes back.
// Bands that are done in time earn an eighth of their time.
const LATE_FOR: Duration = Duration::from_millis(400);
const EARNED: u32 = 8;
// How many frames tell the pace of the page. One of them comes some milliseconds
// early or late.
const FRAMES: u32 = 8;
// After how many frames with ever smaller bands their size is not what makes
// them late.
const SMALLER: u32 = 6;

// The pixels of one band.
#[derive(Clone, Copy)]
pub(crate) struct MotionShare {
    pub(crate) pixels: u64,
    // The bands got smaller once, so they are near what the GPU can do.
    pub(crate) settled: bool,
}

pub(crate) struct MotionPace {
    // The fewest pixels of a band.
    least: u64,
    late: Duration,
    // The frames since the pace was last told, and their time.
    frames: u32,
    time: Duration,
    // The least time of late for that many frames, and the share at which the
    // page kept it.
    pace: Duration,
    kept: u64,
    // How many bands the GPU has at the end of a frame and is still in time. A
    // frame that waits in the queue of the display starts late on the GPU, and
    // the band behind it with it.
    queued: usize,
    // For how many frames the bands got smaller and stayed late, and the share
    // before.
    smaller: (u32, u64),
    // For how many frames the GPU was done with all bands.
    idle: u32,
}

impl MotionPace {
    pub(crate) fn new(least: u64) -> Self {
        Self {
            least,
            late: LATE_FOR,
            frames: 0,
            time: Duration::ZERO,
            pace: Duration::ZERO,
            kept: least,
            queued: 0,
            smaller: (0, 0),
            idle: 0,
        }
    }

    // Sizes the next band after a frame that came `since` the one before. The
    // GPU has `held` bands then. `ended` are the pixels of the largest one with
    // which it is done.
    pub(crate) fn size(
        &mut self,
        share: &mut MotionShare,
        held: usize,
        ended: Option<u64>,
        since: Duration,
    ) {
        self.idle = if held == 0 { self.idle + 1 } else { 0 };
        if self.idle == FRAMES {
            self.queued = 0;
        }
        match ended {
            Some(pixels) if held <= self.queued => {
                self.smaller.0 = 0;
                self.late = LATE_FOR.min(self.late + since / EARNED);
                // Each step past what the GPU can do makes a frame late.
                let more = share.pixels / if share.settled { 16 } else { 8 };
                // The last band of a strip says nothing of a larger one.
                share.pixels = share.pixels.max((share.pixels + more).min(pixels * 2));
            }
            _ => {
                self.late = self.late.saturating_sub(since);
                if self.late.is_zero() {
                    self.get_smaller(share, held);
                }
            }
        }
        self.frames += 1;
        self.time += since;
        if self.frames == FRAMES {
            self.frames = 0;
            let time = std::mem::take(&mut self.time);
            self.keep_pace(share, time);
        }
    }

    fn get_smaller(&mut self, share: &mut MotionShare, held: usize) {
        if self.smaller.0 == 0 {
            self.smaller.1 = share.pixels;
        }
        self.smaller.0 += 1;
        if self.smaller.0 > SMALLER && held > self.queued {
            self.queued = held;
            self.late = LATE_FOR;
            share.pixels = self.smaller.1;
            self.smaller.0 = 0;
            return;
        }
        share.settled = true;
        share.pixels = self.least.max(share.pixels - share.pixels / 8);
    }

    // A page that loses refreshes to the bands gives them more time, and they
    // are done. So its frames tell what the bands do not.
    fn keep_pace(&mut self, share: &mut MotionShare, time: Duration) {
        if self.pace.is_zero() || time < self.pace {
            self.pace = time;
        }
        if time > self.pace * 23 / 20 {
            share.settled = true;
            share.pixels = share.pixels.min(self.kept);
        } else {
            self.kept = share.pixels;
        }
        // The page may have more to draw than before.
        self.pace += self.pace / 16;
    }
}
