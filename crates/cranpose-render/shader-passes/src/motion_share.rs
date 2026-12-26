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

// The pixels of one band.
#[derive(Clone, Copy)]
pub(crate) struct MotionShare {
    pub(crate) pixels: u64,
    // The bands got smaller once, so they are near what the GPU can do.
    pub(crate) settled: bool,
}

// What a frame finds of the band after the frame before.
pub(crate) enum LastBand {
    Done { pixels: u64 },
    Late,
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
        }
    }

    // Sizes the next band after a frame that came `since` the one before.
    pub(crate) fn size(&mut self, share: &mut MotionShare, band: &LastBand, since: Duration) {
        match *band {
            LastBand::Done { pixels } => {
                self.late = LATE_FOR.min(self.late + since / EARNED);
                // Each step past what the GPU can do makes a frame late.
                let more = share.pixels / if share.settled { 16 } else { 8 };
                // The last band of a strip says nothing of a larger one.
                share.pixels = share.pixels.max((share.pixels + more).min(pixels * 2));
            }
            LastBand::Late => {
                self.late = self.late.saturating_sub(since);
                if self.late.is_zero() {
                    share.settled = true;
                    share.pixels = self.least.max(share.pixels - share.pixels / 8);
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
