//! The size of the bands that the GPU paints between the frames of a page in motion.

use std::time::Duration;

// For how long the bands may be late before they get smaller. A phone raises the
// clock of a GPU that is never without work, and the page gets refreshes back.
// Bands that are done in time earn an eighth of their time.
const LATE_FOR: Duration = Duration::from_millis(400);
const EARNED: u32 = 8;
// How many frames tell the pace of the page. One of them comes some milliseconds
// early or late.
const FRAMES: u32 = 16;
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

pub(crate) struct MotionBands {
    // The fewest pixels of a band.
    least: u64,
    late: Duration,
    // How many bands the GPU has at the end of a frame and is still in time. A
    // frame that waits in the queue of the display starts late on the GPU, and
    // the band behind it with it.
    queued: usize,
    // How many more frames made the bands smaller than found one done in time,
    // and the share before.
    smaller: (u32, u64),
    // The frames since the pace was last told, and their time.
    frames: u32,
    time: Duration,
    // The least time of late for one frame, and the share at which the page
    // kept it. Then whether it lost it since.
    pace: Duration,
    kept: u64,
    lost: bool,
}

impl MotionBands {
    pub(crate) fn new(least: u64) -> Self {
        Self {
            least,
            late: LATE_FOR,
            queued: 0,
            smaller: (0, 0),
            frames: 0,
            time: Duration::ZERO,
            pace: Duration::ZERO,
            kept: least,
            lost: false,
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
        self.frames += 1;
        self.time += since;
        let late = if self.pace.is_zero() {
            Duration::ZERO
        } else {
            self.time.saturating_sub(self.pace * self.frames)
        };
        // After one lost refresh the bands stay as they are. The second one
        // makes them smaller, since a finger may lose one as well.
        let lost_one = late > self.pace * 3 / 4;
        if late > self.pace * 7 / 4 {
            self.lose_pace(share, ended);
        } else if self.frames == FRAMES {
            self.keep_pace(share.pixels);
        }
        match ended {
            Some(pixels) if held <= self.queued => {
                self.smaller.0 = self.smaller.0.saturating_sub(1);
                self.late = LATE_FOR.min(self.late + since / EARNED);
                if lost_one {
                    return;
                }
                // Each step past what the GPU can do makes a frame late.
                let more = share.pixels / if share.settled { 16 } else { 8 };
                // The last band of a strip says nothing of a larger one.
                share.pixels = share.pixels.max((share.pixels + more).min(pixels * 2));
            }
            _ => {
                self.late = self.late.saturating_sub(since);
                if self.late.is_zero() {
                    self.shrink(share, held);
                }
            }
        }
    }

    fn keep_pace(&mut self, share: u64) {
        let pace = std::mem::take(&mut self.time) / FRAMES;
        if self.pace.is_zero() || pace < self.pace {
            self.pace = pace;
        }
        self.frames = 0;
        self.kept = share;
        self.lost = false;
    }

    // A page that loses refreshes to the bands gives them more time, and they
    // are in time. So its frames tell what the bands do not.
    fn lose_pace(&mut self, share: &mut MotionShare, ended: Option<u64>) {
        if self.lost {
            // Smaller bands did not help. So the page has more to draw than
            // before, or its frames wait in no queue any more and come late
            // behind the bands that were in time until then. The next ones tell.
            self.pace = self.time / self.frames;
            self.queued = 0;
            self.late = Duration::ZERO;
        }
        self.lost = true;
        // An uneven page loses more refreshes in one row of frames than in the
        // next, and not all of that is the bands'.
        self.pace += (self.time / self.frames - self.pace) / 8;
        share.settled = true;
        // A queue shows a loss late, so the last size may cost one as well.
        // A band is an even part of its strip, so its share may be larger.
        let kept = share.pixels.min(self.kept);
        let kept = ended.map_or(kept, |pixels| kept.min(pixels));
        self.kept = self.least.max(kept - kept / 8);
        share.pixels = self.kept;
        self.frames = 0;
        self.time = Duration::ZERO;
    }

    fn shrink(&mut self, share: &mut MotionShare, held: usize) {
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
}
