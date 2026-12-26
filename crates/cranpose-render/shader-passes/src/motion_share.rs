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
// For how many times that many frames the bands stay under the size that cost
// the page a refresh.
const HOLD: u32 = 8;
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
    // For how many frames the bands got smaller and stayed late, and the share
    // before.
    smaller: (u32, u64),
    // The frames since the pace was last told, and their time.
    frames: u32,
    time: Duration,
    // The least time of late for that many frames, and the share at which the
    // page kept it.
    pace: Duration,
    kept: u64,
    // The most that a band gets for now, and for how long.
    limit: u64,
    hold: u32,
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
            limit: u64::MAX,
            hold: 0,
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
        if self.frames == FRAMES {
            self.frames = 0;
            let time = std::mem::take(&mut self.time);
            self.keep_pace(share, time);
        }
        match ended {
            Some(pixels) if held <= self.queued => {
                self.smaller.0 = 0;
                self.late = LATE_FOR.min(self.late + since / EARNED);
                // Each step past what the GPU can do makes a frame late.
                let more = share.pixels / if share.settled { 16 } else { 8 };
                // The last band of a strip says nothing of a larger one.
                share.pixels = share
                    .pixels
                    .max((share.pixels + more).min(pixels * 2).min(self.limit));
            }
            _ => {
                self.late = self.late.saturating_sub(since);
                if self.late.is_zero() {
                    self.get_smaller(share, held);
                }
            }
        }
    }

    // A page that loses refreshes to the bands gives them more time, and they
    // are in time. So its frames tell what the bands do not.
    fn keep_pace(&mut self, share: &mut MotionShare, time: Duration) {
        if self.pace.is_zero() || time < self.pace {
            self.pace = time;
        }
        // One lost refresh is more than that.
        if time > self.pace * 27 / 25 {
            share.settled = true;
            // A queue shows a loss late, so the last size may cost one as well.
            let kept = share.pixels.min(self.kept);
            self.kept = self.least.max(kept - kept / 8);
            share.pixels = self.kept;
            self.limit = self.kept;
            self.hold = HOLD;
            // The page may have more to draw than before.
            self.pace += self.pace / 8;
            // Frames that wait in no queue any more come late behind the bands
            // that were in time until then. The next ones tell.
            self.queued = 0;
            self.late = Duration::ZERO;
        } else {
            self.kept = share.pixels;
            self.hold = self.hold.saturating_sub(1);
            if self.hold == 0 {
                self.limit = u64::MAX;
            }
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
}
