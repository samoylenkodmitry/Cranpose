//! The bands of a picture that the GPU paints between the frames of a page.

use std::{collections::VecDeque, ops::RangeInclusive, sync::Arc, time::Duration};

use crate::{
    draw_costs::EstimatedDrawCosts,
    motion_share::{MotionBands, MotionShare},
};

// The bands of a first painting that take as long as one submit of a draw.
const BANDS_A_SUBMIT: u64 = 50;
// The edge of a tile of the GPUs that draw in tiles. A tile in two bands is
// drawn twice.
const TILE: u32 = 16;
// The fewest pixels of a band.
const LEAST_PIXELS: u64 = (TILE * TILE) as u64;
// The most bands of a picture, so that it ends on a page that keeps the GPU
// at work.
const MOST_BANDS: u64 = 1800;
// How many bands the GPU has at once. While the page rests the second one keeps
// it at work until the next frame comes. While the page moves it is there for a
// late first one: a phone raises the clock of a GPU that is never without work,
// and the page gets its refreshes back.
const BANDS_AT_ONCE: usize = 2;
// For how long one of these bands keeps the GPU at most. A page that starts to
// move waits for both.
const BAND_AT_REST: Duration = Duration::from_millis(16);
// The same while nothing is known of the page. The next frame may move.
const FIRST_BANDS: Duration = Duration::from_millis(4);
// A page that drew nothing new for that long rests. Under a slow finger some
// frames have nothing to draw.
const REST_AFTER: Duration = Duration::from_millis(100);
// For how long the first band of a page in motion keeps the GPU at a known pace.
const BAND_IN_MOTION: Duration = Duration::from_millis(4);
// For how long after a frame the turns between frames go on. A page without
// frames is not in sight, and some systems refuse the work of its GPU.
const FRAMES_LAST: Duration = Duration::from_millis(50);
// The times between two looks at the GPU, and the one while it has not begun with
// a band.
const LEAST_WAIT: Duration = Duration::from_micros(250);
const WAIT_TO_BEGIN: Duration = Duration::from_millis(1);
const MOST_WAIT: Duration = Duration::from_millis(8);
// How many times larger than the last band the next one is at most.
const GROWTH: u32 = 8;
// The first rows may be the cheap ones. So a band takes this part of the time so
// far, or `BAND_IN_MOTION`, as long as the ones before it are short.
const RISK: u32 = 4;

/// Whether the frame before a band drew the page or left it as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageMotion {
    /// The page drew something new.
    Moves,
    /// The page drew again what it showed. A pipeline may have landed.
    Repeats,
    /// The page had nothing to draw.
    Rests,
}

/// What a turn finds of the bands before it. Each frame ends with one. Between
/// two frames the end of a band brings another one.
#[derive(Clone, Copy, Debug)]
pub struct BandTurn {
    /// What the frame did that ended, or `None` between two frames.
    pub frame: Option<PageMotion>,
    /// How many bands the GPU is not done with.
    pub at_work: usize,
    /// How many of these it has not begun: it still works on, or waits for, what
    /// came before them.
    pub waiting: usize,
    /// The time since the turn before.
    pub since: Duration,
}

/// The bands of one picture. Each is a submit of its own after a frame, short
/// enough that the page keeps its rate.
pub trait DrawBands: Send {
    /// Takes up what a turn found, which sizes the bands to come.
    fn turn(&mut self, turn: BandTurn);

    /// The next band that the GPU gets in this turn, as `(x, y, width, height)`.
    fn next(&mut self) -> Option<(u32, u32, u32, u32)>;

    /// After how long the GPU may be done with a band, for a turn before the
    /// next frame. `None` leaves the next turn to that frame.
    fn look_after(&self) -> Option<Duration>;

    /// Whether the GPU painted the whole picture.
    fn is_whole(&self) -> bool;

    /// Keeps for the next picture what this one told. Returns what
    /// [`DrawCosts::learn`](crate::DrawCosts::learn) does.
    fn end(&mut self) -> Option<Vec<u8>>;
}

// How many pixels one band draws.
#[derive(Clone, Copy)]
pub(crate) struct Shares {
    at_rest: u64,
    in_motion: MotionShare,
}

impl Shares {
    // Takes up that the GPU takes `time` for `pixels`, which a page in motion may
    // draw next.
    fn tell_motion(&mut self, pixels: u64, time: Duration) {
        let told = pixels_in(BAND_IN_MOTION, pixels, time);
        if !self.in_motion.settled {
            self.in_motion.pixels = self.in_motion.pixels.max(told);
        }
    }
}

// What the frames told of the page.
#[derive(Clone, Copy, PartialEq)]
enum Page {
    // It drew no more than what it showed since it asked for the picture. The
    // next frame may draw as well.
    Unknown,
    Moves,
    Rests,
}

pub(crate) struct EstimatedBands {
    costs: Arc<EstimatedDrawCosts>,
    source: u64,
    size: (u32, u32),
    // Where the next band starts.
    at: (u32, u32),
    shares: Shares,
    // What the page does, and what the last frame did.
    page: Page,
    frame: PageMotion,
    since_frame: Duration,
    // The time since the page drew something new.
    still: Duration,
    motion: MotionBands,
    // The fewest pixels of a band.
    least: u64,
    // The pixels of the bands that the GPU has, the first one first, and for
    // how long it worked on that one at least and at most.
    given: VecDeque<u64>,
    first: RangeInclusive<Duration>,
    // Whether it has not begun with the first one.
    waits: bool,
    // The pixels of the band that ended last, and the most that it took.
    ended: Option<(u64, Duration)>,
    // The pixels of the bands of the last turn that gave any, and the time since.
    // The first band of a turn starts it.
    run: (u64, Duration),
    run_starts: bool,
    // Since the last frame: the pixels of the bands given, and the largest one
    // that ended. Then what the page did when the last one was given.
    fresh: u64,
    largest: Option<u64>,
    given_in: Page,
    bands: u32,
    // For how long the GPU had bands, and for how much of it no more than
    // bands.
    whole: Duration,
    at_work: Duration,
}

impl EstimatedBands {
    // The bands of a picture whose whole draw goes into `submits`. `known`
    // holds the shares after the last painting of the shader.
    pub(crate) fn new(
        costs: Arc<EstimatedDrawCosts>,
        (source, size): (u64, (u32, u32)),
        submits: u32,
        known: Option<Shares>,
    ) -> Self {
        let page = known.map_or(Page::Unknown, |_| Page::Moves);
        let first = pixels_of(size) / u64::from(submits) / BANDS_A_SUBMIT;
        let least = LEAST_PIXELS.max(pixels_of(size) / MOST_BANDS);
        Self {
            costs,
            source,
            size,
            at: (0, 0),
            shares: known.unwrap_or(Shares {
                at_rest: first,
                in_motion: MotionShare {
                    pixels: first,
                    settled: false,
                },
            }),
            page,
            frame: PageMotion::Moves,
            since_frame: Duration::ZERO,
            still: REST_AFTER,
            motion: MotionBands::new(least),
            least,
            given: VecDeque::with_capacity(BANDS_AT_ONCE),
            first: Duration::ZERO..=Duration::ZERO,
            waits: false,
            ended: None,
            run: (0, Duration::ZERO),
            run_starts: false,
            fresh: 0,
            largest: None,
            given_in: page,
            bands: 0,
            whole: Duration::ZERO,
            at_work: Duration::ZERO,
        }
    }

    // What the page does by a `frame` that ended now. A page rests once it has
    // drawn nothing new for a while. One that only repeats itself takes twice as
    // long for that.
    fn page_of(&mut self, frame: PageMotion) -> Page {
        match frame {
            // The first turn is that of the frame that asked for the picture.
            PageMotion::Moves if self.bands == 0 => return self.page,
            PageMotion::Moves => self.still = Duration::ZERO,
            PageMotion::Repeats | PageMotion::Rests => self.still += self.since_frame,
        }
        match frame {
            _ if self.still < REST_AFTER => Page::Moves,
            PageMotion::Repeats if self.still < REST_AFTER * 2 => Page::Unknown,
            _ => Page::Rests,
        }
    }

    // The pixels of the next band in this turn.
    fn room(&self) -> Option<u64> {
        let share = match self.page {
            _ if self.since_frame > FRAMES_LAST => return None,
            Page::Rests => self.shares.at_rest,
            Page::Unknown => {
                let share = self.shares.at_rest;
                let known = |(told, time)| share.min(pixels_in(FIRST_BANDS, told, time));
                self.ended.map_or(share / BANDS_AT_ONCE as u64, known)
            }
            // A page in motion gets one band after each frame.
            Page::Moves if self.fresh > 0 => return None,
            Page::Moves => self.shares.in_motion.pixels,
        };
        (self.given.len() < BANDS_AT_ONCE).then_some(share.max(self.least))
    }

    // The pixels of a band at rest for a GPU that took `time` for `pixels`. A
    // pass has a cost of its own, so a short time tells of `GROWTH` times its
    // pixels at most.
    fn pixels_at_rest(&self, pixels: u64, time: Duration) -> u64 {
        // A long time is that between two turns rather than that of the band.
        let band = if time < BAND_AT_REST / 2 {
            (self.whole / RISK).clamp(BAND_IN_MOTION, BAND_AT_REST)
        } else {
            BAND_AT_REST
        };
        pixels_in(band, pixels, time.max(band / GROWTH))
    }

    // Sizes the bands of a page at rest. `ended` holds the pixels of a band
    // and the most that the GPU needed for it. `run` tells the same of the last
    // ones where it is done with all. It was without work then, and a phone's
    // GPU at work gets faster.
    fn size_at_rest(&mut self, ended: Option<(u64, Duration)>) {
        let mut share = self.shares.at_rest;
        if let Some((pixels, time)) = ended {
            share = share.max(self.pixels_at_rest(pixels, time));
        }
        match self.given.front() {
            Some(&first) if *self.first.start() > BAND_AT_REST => {
                share = share.min(self.pixels_at_rest(first, *self.first.start()));
            }
            None if self.run.1 < BAND_AT_REST * 2 => {
                let more = share + share / 8;
                share = more.max(self.pixels_at_rest(self.run.0, self.run.1));
            }
            _ => {}
        }
        self.shares.at_rest = share;
    }

    // Takes the first `done` bands off those that the GPU has. Returns what tells
    // most of its pace: the pixels of one or two of them, and the most that it
    // took for these.
    fn end_bands(&mut self, done: usize, since: Duration, rests: bool) -> Option<(u64, Duration)> {
        let (least, most) = (*self.first.start(), *self.first.end() + since);
        self.largest = self
            .largest
            .max(self.given.iter().take(done).copied().max());
        // Two bands took no more than the time of the first one, and the second
        // one no more than that since the turn before.
        let ended = self.given.drain(..done).fold(None, |before, pixels| {
            Some(before.map_or((pixels, most), |(before, _)| {
                faster((before + pixels, most), (pixels, since))
            }))
        });
        self.ended = ended.or(self.ended);
        self.first = if self.given.is_empty() {
            Duration::ZERO..=Duration::ZERO
        } else if ended.is_some() {
            Duration::ZERO..=since
        } else if rests {
            least + since..=most
        } else {
            // The page had the GPU as well.
            Duration::ZERO..=most
        };
        ended
    }

    // Sizes the bands of a page in motion after a `frame` that ended now.
    fn end_frame(&mut self, frame: PageMotion, page_before: Page) {
        let since = std::mem::take(&mut self.since_frame);
        let frame_before = std::mem::replace(&mut self.frame, frame);
        let drew = (frame_before, frame) == (PageMotion::Moves, PageMotion::Moves);
        let held = self.given.len();
        let largest = self.largest.take();
        let moves = page_before != Page::Rests && self.page == Page::Moves;
        if moves && drew && self.bands > 0 && (held == 0 || self.given_in != Page::Rests) {
            // A frame that found no room for a band makes the last one late.
            let ended = largest.filter(|_| self.fresh > 0);
            self.motion
                .size(&mut self.shares.in_motion, held, ended, since);
        }
        self.fresh = 0;
    }

    // The next band of `pixels` at most: whole rows of tiles, or an equal part
    // of what is left of a row.
    fn cut(&mut self, pixels: u64) -> (u32, u32, u32, u32) {
        let ((width, height), (x, y)) = (self.size, self.at);
        let tiles = |pixels: u64| u32::try_from(pixels).unwrap_or(u32::MAX) / TILE * TILE;
        let left = height - y;
        let rows = tiles(pixels / u64::from(width));
        if x == 0 && rows >= left.min(TILE) {
            let rows = rows.min(left);
            self.at = (0, y + rows);
            return (0, y, width, rows);
        }
        let row = left.min(TILE);
        let most = tiles(pixels / u64::from(row)).max(TILE);
        let part = (width - x).div_ceil((width - x).div_ceil(most));
        let columns = part.next_multiple_of(TILE).min(width - x);
        self.at = if x + columns == width {
            (0, y + row)
        } else {
            (x + columns, y)
        };
        (x, y, columns, row)
    }
}

impl DrawBands for EstimatedBands {
    fn turn(&mut self, turn: BandTurn) {
        let done = self.given.len().saturating_sub(turn.at_work);
        let begun = done > 0 || turn.waiting < turn.at_work;
        if begun && !self.given.is_empty() {
            self.whole += turn.since;
        }
        self.since_frame += turn.since;
        let page = turn.frame.map_or(self.page, |frame| self.page_of(frame));
        let page_before = std::mem::replace(&mut self.page, page);
        let rests = (page_before, page) == (Page::Rests, Page::Rests);
        let ended = self.end_bands(done, turn.since, rests);
        self.run.1 += turn.since;
        if rests && !self.waits && !self.given.is_empty() {
            self.at_work += turn.since;
        }
        self.waits = turn.waiting > 0 && turn.waiting >= turn.at_work;
        if self.waits {
            self.first = Duration::ZERO..=Duration::ZERO;
        }
        match (page_before, page) {
            (Page::Rests, Page::Rests) | (Page::Unknown, Page::Unknown) => {
                self.size_at_rest(ended);
            }
            (Page::Rests, Page::Moves) => {
                // Nothing is known of the page. A quarter leaves it most of the GPU.
                let share = self.shares.at_rest / 4;
                self.shares.tell_motion(share, BAND_IN_MOTION);
            }
            (Page::Moves, Page::Moves) => {
                if let Some((pixels, time)) = ended {
                    let time = time.max(BAND_IN_MOTION / GROWTH);
                    self.shares.tell_motion(pixels, time);
                }
            }
            _ => {}
        }
        if let Some(frame) = turn.frame {
            self.end_frame(frame, page_before);
        }
        self.run_starts = true;
    }

    fn next(&mut self) -> Option<(u32, u32, u32, u32)> {
        if self.at.1 >= self.size.1 {
            return None;
        }
        let share = self.room()?;
        let band = self.cut(share);
        let pixels = pixels_of((band.2, band.3));
        self.given.push_back(pixels);
        if std::mem::take(&mut self.run_starts) {
            self.run = (0, Duration::ZERO);
        }
        self.fresh += pixels;
        self.run.0 += pixels;
        self.given_in = self.page;
        self.bands += 1;
        Some(band)
    }

    fn look_after(&self) -> Option<Duration> {
        let looks = match self.page {
            _ if self.since_frame > FRAMES_LAST => false,
            Page::Unknown | Page::Rests => true,
            // The time of a band sizes the next one. Nothing follows the last band
            // but the next frame.
            Page::Moves => !self.shares.in_motion.settled || self.at.1 >= self.size.1,
        };
        let &pixels = self.given.front().filter(|_| looks)?;
        if self.waits {
            return Some(WAIT_TO_BEGIN);
        }
        let took = *self.first.end();
        // A larger band than the last one takes less than its pixels tell: a
        // pass and a submit cost some time of their own.
        let told = self.ended.filter(|&(told, _)| pixels <= told);
        let all = told.map_or(0, |(told, time)| as_micros(time) * pixels / told);
        let left = Duration::from_micros(all).saturating_sub(took);
        Some((left * 3 / 4).max(took / 4).clamp(LEAST_WAIT, MOST_WAIT))
    }

    fn is_whole(&self) -> bool {
        self.at.1 >= self.size.1 && self.given.is_empty()
    }

    fn end(&mut self) -> Option<Vec<u8>> {
        // The next picture may be one of a page that draws each frame.
        let pixels = pixels_of(self.size);
        self.shares.tell_motion(pixels, self.whole);
        let first = self
            .costs
            .keep_painting(self.source, self.shares, (pixels, self.whole));
        if first {
            log::info!(
                "[heavy draw] shader {:x} painted in {} bands in {:.0} ms",
                self.source,
                self.bands,
                self.whole.as_secs_f64() * 1000.0,
            );
        }
        self.costs
            .learn_painting(self.source, self.size, self.at_work..=self.whole)
    }
}

fn pixels_of((width, height): (u32, u32)) -> u64 {
    u64::from(width) * u64::from(height)
}

fn as_micros(time: Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap_or(u64::MAX)
}

// Which one of two bands tells of a faster GPU.
fn faster(one: (u64, Duration), other: (u64, Duration)) -> (u64, Duration) {
    if one.0 * as_micros(other.1) < other.0 * as_micros(one.1) {
        other
    } else {
        one
    }
}

// The pixels that a GPU paints in `band` which took `time` for `pixels`.
fn pixels_in(band: Duration, pixels: u64, time: Duration) -> u64 {
    pixels.saturating_mul(as_micros(band)) / as_micros(time).max(1)
}
