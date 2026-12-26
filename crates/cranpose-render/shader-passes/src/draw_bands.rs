//! The bands of a picture that the GPU paints between the frames of a page.

use std::{collections::VecDeque, ops::RangeInclusive, sync::Arc, time::Duration};

use crate::draw_costs::EstimatedDrawCosts;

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
// A page that drew nothing for that long rests. Under a slow finger some frames
// have nothing to draw.
const REST_AFTER: Duration = Duration::from_millis(100);
// For how long in all the bands of a page in motion may be late in one picture
// before they get smaller. A phone raises the clock of its GPU in that time.
const LATE_FOR: Duration = Duration::from_millis(400);

/// Whether the frame before a band drew the page or left it as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageMotion {
    /// The page drew.
    Moves,
    /// The page had nothing to draw.
    Rests,
}

/// What the end of a frame finds of the bands before it.
#[derive(Clone, Copy, Debug)]
pub struct BandTurn {
    /// What the frame did.
    pub page: PageMotion,
    /// How many bands the GPU is not done with.
    pub at_work: usize,
    /// The time since the turn before.
    pub since: Duration,
}

/// The bands of one picture. Each is a submit of its own after a frame, short
/// enough that the page keeps its rate.
pub trait DrawBands {
    /// Takes up what the end of a frame found, which sizes the bands to come.
    fn turn(&mut self, turn: BandTurn);

    /// The next band that the GPU gets after this frame, as
    /// `(x, y, width, height)`.
    fn next(&mut self) -> Option<(u32, u32, u32, u32)>;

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
    in_motion: u64,
    // The bands in motion got smaller, so the share is near what the GPU can
    // do.
    settled: bool,
}

pub(crate) struct EstimatedBands {
    costs: Arc<EstimatedDrawCosts>,
    source: u64,
    size: (u32, u32),
    // Where the next band starts.
    at: (u32, u32),
    shares: Shares,
    // What the page does, and what the last frame did.
    page: PageMotion,
    frame: PageMotion,
    // The time since the page drew, and for how long the bands may still be
    // late.
    still: Duration,
    late: Duration,
    // The time between the last two frames that drew a page in motion, and the
    // least of late for three of them.
    between: Duration,
    pace: Duration,
    // The pixels of the bands that the GPU has, the first one first, and for
    // how long it worked on that one at least and at most.
    given: VecDeque<u64>,
    first: RangeInclusive<Duration>,
    // The pixels of the bands given after the last frame, and what the page
    // did when the last one was given.
    fresh: u64,
    given_in: PageMotion,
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
        let first = pixels_of(size) / u64::from(submits) / BANDS_A_SUBMIT;
        Self {
            costs,
            source,
            size,
            at: (0, 0),
            shares: known.unwrap_or(Shares {
                at_rest: first,
                in_motion: first,
                settled: false,
            }),
            page: PageMotion::Moves,
            frame: PageMotion::Moves,
            still: REST_AFTER,
            late: LATE_FOR,
            between: Duration::ZERO,
            pace: Duration::ZERO,
            given: VecDeque::with_capacity(BANDS_AT_ONCE),
            first: Duration::ZERO..=Duration::ZERO,
            fresh: 0,
            given_in: PageMotion::Moves,
            bands: 0,
            whole: Duration::ZERO,
            at_work: Duration::ZERO,
        }
    }

    // Sizes the bands of a page at rest. `ended` holds the pixels of a band
    // and the most that the GPU needed for it. `since` is that time for all
    // fresh ones where it is done with all. It was without work then, and a
    // phone's GPU at work gets faster.
    fn size_at_rest(&mut self, ended: Option<(u64, Duration)>, since: Duration) {
        let share = &mut self.shares.at_rest;
        if let Some((pixels, time)) = ended {
            *share = (*share).max(pixels_in_a_band(pixels, time));
        }
        match self.given.front() {
            Some(&first) if *self.first.start() > BAND_AT_REST => {
                *share = (*share).min(pixels_in_a_band(first, *self.first.start()));
            }
            Some(_) => {}
            None if since < BAND_AT_REST * 2 => {
                let more = *share + *share / 8;
                *share = more.max(pixels_in_a_band(self.fresh, since));
            }
            None => {}
        }
    }

    // Sizes the band after each frame of a page in motion. The frame after it
    // finds it done `since` the one before, or waited for it.
    fn size_in_motion(&mut self, since: Duration) {
        let slower = self.is_slower(since);
        let share = &mut self.shares.in_motion;
        if self.given.is_empty() && !slower {
            // Each step past what the GPU can do makes a frame late.
            let more = *share / if self.shares.settled { 16 } else { 8 };
            // The last band of a strip says nothing of a larger one.
            *share = (*share).max((*share + more).min(self.fresh * 2));
        } else if slower || self.given_in == PageMotion::Moves {
            self.late = self.late.saturating_sub(since);
            if self.late.is_zero() {
                self.shares.settled = true;
                *share -= *share / 8;
            }
        }
    }

    // Whether the last frames were further apart than those before: a page that
    // loses refreshes to the bands gives them more time.
    fn is_slower(&mut self, since: Duration) -> bool {
        let before = std::mem::replace(&mut self.between, since);
        if before.is_zero() {
            return false;
        }
        let three = before + since;
        if self.pace.is_zero() || three < self.pace {
            self.pace = three;
        }
        let slower = three > self.pace * 5 / 4;
        self.pace += self.pace / 32;
        slower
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
        if !self.given.is_empty() {
            self.whole += turn.since;
        }
        match turn.page {
            PageMotion::Rests => self.still += turn.since,
            // The first turn is that of the frame that asked for the picture.
            PageMotion::Moves if self.bands == 0 => {}
            PageMotion::Moves => self.still = Duration::ZERO,
        }
        let page = if turn.page == PageMotion::Rests && self.still >= REST_AFTER {
            PageMotion::Rests
        } else {
            PageMotion::Moves
        };
        let page_before = std::mem::replace(&mut self.page, page);
        let frame_before = std::mem::replace(&mut self.frame, turn.page);
        let drew = (frame_before, turn.page) == (PageMotion::Moves, PageMotion::Moves);
        let rests = (page_before, page) == (PageMotion::Rests, PageMotion::Rests);
        let (least, most) = (*self.first.start(), *self.first.end() + turn.since);
        let ended = (self.given.drain(..done).next()).map(|pixels| (pixels, most));
        self.first = if self.given.is_empty() {
            Duration::ZERO..=Duration::ZERO
        } else if ended.is_some() {
            Duration::ZERO..=turn.since
        } else if rests {
            least + turn.since..=most
        } else {
            // The page had the GPU as well.
            Duration::ZERO..=most
        };
        if rests {
            if !self.given.is_empty() {
                self.at_work += turn.since;
            }
            self.size_at_rest(ended, turn.since);
        } else if drew && self.bands > 0 {
            self.size_in_motion(turn.since);
        } else {
            self.between = Duration::ZERO;
        }
        self.fresh = 0;
    }

    fn next(&mut self) -> Option<(u32, u32, u32, u32)> {
        // A page in motion gets one band after each frame.
        let more = self.page == PageMotion::Rests || self.fresh == 0;
        if self.at.1 >= self.size.1 || self.given.len() >= BANDS_AT_ONCE || !more {
            return None;
        }
        let share = match self.page {
            PageMotion::Rests => self.shares.at_rest,
            PageMotion::Moves => self.shares.in_motion,
        };
        let least = LEAST_PIXELS.max(pixels_of(self.size) / MOST_BANDS);
        let band = self.cut(share.max(least));
        let pixels = pixels_of((band.2, band.3));
        self.given.push_back(pixels);
        self.fresh += pixels;
        self.given_in = self.page;
        self.bands += 1;
        Some(band)
    }

    fn is_whole(&self) -> bool {
        self.at.1 >= self.size.1 && self.given.is_empty()
    }

    fn end(&mut self) -> Option<Vec<u8>> {
        if self.costs.keep_shares(self.source, self.shares) {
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

// The pixels that a GPU paints in `BAND_AT_REST` which took `time` for
// `pixels`. A pass has a cost of its own, so a short time tells of twice its
// pixels at most.
fn pixels_in_a_band(pixels: u64, time: Duration) -> u64 {
    let micros = |time: Duration| u64::try_from(time.as_micros()).unwrap_or(u64::MAX);
    let most = micros(BAND_AT_REST);
    pixels.saturating_mul(most) / micros(time).max(most / 2)
}
