//! Whether the frames of a page in motion have room for a whole draw.

use std::time::Duration;

// How many frames tell the pace of the page.
const FRAMES: u32 = 16;
// The most time between two refreshes of a page that loses none.
const REFRESH: Duration = Duration::from_micros(16_667);
// Draws in one frame, and frames of an animation that paused between them.
const SAME_FRAME: Duration = Duration::from_millis(1);
const PAUSED: Duration = Duration::from_millis(100);
// How many frames get no whole draw after one that cost refreshes: the first
// time, and after many of them.
const PAUSE: u32 = 64;
const LONGEST_PAUSE: u32 = 8192;

// What the paintings and the frames tell of the whole draws of a shader.
pub(crate) struct WholeDraws {
    // The pixels of the last painting, and the most that the GPU takes for them.
    painted: (u64, Duration),
    // The frames since the pace was last told, and their time.
    frames: u32,
    time: Duration,
    // The least time of `FRAMES` for one of them, or `None` before the first ones.
    pace: Option<Duration>,
    // How much later than usual the frames with such a draw came by now.
    over: Duration,
    // The last frame drew the effect itself.
    drew: bool,
    // How late `FRAMES` without such a draw come: on average, and at most lately.
    usual: Duration,
    latest: Duration,
    // How many frames get no whole draw, and how many after the next loss.
    wait: u32,
    pause: u32,
}

impl WholeDraws {
    pub(crate) fn new(painted: (u64, Duration)) -> Self {
        Self {
            painted,
            frames: 0,
            time: Duration::ZERO,
            pace: None,
            over: Duration::ZERO,
            drew: false,
            usual: Duration::ZERO,
            latest: Duration::ZERO,
            wait: 0,
            pause: PAUSE,
        }
    }

    // Takes up that the GPU took `time` at most for the bands of `pixels`. The
    // least of these times tells most, so a longer one counts for little.
    pub(crate) fn learn(&mut self, pixels: u64, time: Duration) {
        let before = self.time_of(pixels);
        let time = before.min(time) + time.saturating_sub(before) / 8;
        self.painted = (pixels, time);
    }

    // What the paintings tell of the time for a draw of `pixels`.
    fn time_of(&self, pixels: u64) -> Duration {
        let (painted, time) = self.painted;
        let nanos = time.as_nanos() * u128::from(pixels) / u128::from(painted.max(1));
        Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
    }

    // How long a frame that comes `since` the last one spends on a draw of
    // `pixels`. `None` where it takes over half of a frame together with
    // `before`, the time of such draws that the frame has, and for a while after
    // the page lost refreshes to it.
    pub(crate) fn next(
        &mut self,
        pixels: u64,
        since: Duration,
        before: Duration,
    ) -> Option<Duration> {
        if since > PAUSED && self.pace.is_some() {
            // What the frames before the pause told still holds.
            self.drew = false;
        } else if since > SAME_FRAME {
            // Each frame of a slow page may come that late.
            self.note_frame(since.min(PAUSED));
        }
        let room = self.pace?.min(REFRESH) / 2;
        let time = self.time_of(pixels);
        let whole = self.wait == 0 && time + before <= room;
        self.drew |= whole;
        whole.then_some(time)
    }

    fn note_frame(&mut self, since: Duration) {
        let drew_whole = std::mem::take(&mut self.drew);
        self.wait = self.wait.saturating_sub(1);
        self.frames += 1;
        // The first ones lose nothing that they could tell.
        let pace = self.pace.unwrap_or(PAUSED);
        // A frame that comes far later waited for something else than the draw,
        // which takes half of a frame at most.
        self.time += since.min(pace * 2);
        let late = self.time.saturating_sub(pace * self.frames);
        let ends = self.frames == FRAMES;
        if !drew_whole {
            if ends {
                self.latest = late.max(self.latest * 7 / 8);
                self.usual = (self.usual * 3 + late) / 4;
                self.end_frames();
            }
            return;
        }
        // A page loses one refresh now and then for reasons of its own, and more
        // on a busy machine. What the draw costs adds up.
        let over = (self.over + late).saturating_sub(self.usual + pace / 4);
        if over > pace * 5 / 4 + self.latest.saturating_sub(self.usual) {
            self.wait = self.pause;
            self.pause = (self.pause * 2).min(LONGEST_PAUSE);
            self.over = Duration::ZERO;
            (self.frames, self.time) = (0, Duration::ZERO);
        } else if ends {
            if over.is_zero() {
                self.pause = self.pause.saturating_sub(FRAMES).max(PAUSE);
            }
            self.over = over;
            self.end_frames();
        }
    }

    fn end_frames(&mut self) {
        let time = std::mem::take(&mut self.time) / FRAMES;
        self.pace = Some(self.pace.map_or(time, |pace| pace.min(time)));
        self.frames = 0;
    }
}
