//! The bands of a picture that the GPU paints between the frames of a page.

use std::{sync::Arc, time::Duration};

use crate::draw_costs::EstimatedDrawCosts;

// The bands of a first painting that take as long as one submit of a draw.
const BANDS_A_SUBMIT: u64 = 50;
// How many rows a band takes that is less wide than the picture: a tile of
// the GPUs that draw in tiles.
const STRIP_ROWS: u32 = 16;
// The fewest pixels of a band: two columns of a strip.
const LEAST_PIXELS: u64 = 2 * STRIP_ROWS as u64;

/// Whether the frame before a band drew the page or left it as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageMotion {
    /// The page drew.
    Moves,
    /// The page had nothing to draw.
    Rests,
}

/// How long the GPU worked on a band, from its submit on.
#[derive(Clone, Copy, Debug, Default)]
pub struct BandTime {
    /// How many frames after its own found the band at work.
    pub late: u32,
    /// The time of the last of these frames, or zero.
    pub at_work: Duration,
    /// The time after which the GPU was found done with the band.
    pub done: Duration,
}

/// The bands of one picture. Each is a submit of its own after a frame, short
/// enough that the GPU is done with it when the next frame comes.
pub trait DrawBands {
    /// The next band as `(x, y, width, height)`, or `None` once the bands
    /// cover the picture.
    fn next(&mut self, page: PageMotion) -> Option<(u32, u32, u32, u32)>;

    /// Sizes the bands to come by the time of the last one. Returns what
    /// [`DrawCosts::learn`](crate::DrawCosts::learn) does.
    fn learn(&mut self, time: BandTime) -> Option<Vec<u8>>;
}

// How many pixels one band draws.
#[derive(Clone, Copy)]
pub(crate) struct Share {
    pixels: u64,
    page: PageMotion,
    // A band was late, so the share is near what the GPU can do.
    settled: bool,
}

impl Share {
    fn of(pixels: u64) -> Self {
        Self {
            pixels: pixels.max(LEAST_PIXELS),
            page: PageMotion::Moves,
            settled: false,
        }
    }

    // A band of `pixels` was done when the next frame reached the GPU.
    fn grow(&mut self, pixels: u64) {
        let more = match (self.settled, self.page) {
            // Each step past what the GPU can do makes a frame late.
            (true, _) => self.pixels / 16,
            (false, PageMotion::Moves) => self.pixels / 2,
            (false, PageMotion::Rests) => self.pixels,
        };
        // The last band of a strip says nothing of a larger one.
        let most = pixels.saturating_mul(2);
        self.pixels = self.pixels.max((self.pixels + more).min(most));
    }

    // A band of `pixels` was at work for `late` frames after its own.
    fn shrink(&mut self, pixels: u64, late: u32) {
        self.settled = true;
        self.pixels = (pixels * 3 / 4 / u64::from(late.max(1))).max(LEAST_PIXELS);
    }

    // The pixels of the next band. A page that starts to move needs the GPU
    // itself.
    fn next(&mut self, page: PageMotion) -> u64 {
        if (self.page, page) == (PageMotion::Rests, PageMotion::Moves) {
            self.pixels = (self.pixels / 2).max(LEAST_PIXELS);
        }
        self.page = page;
        self.pixels
    }
}

pub(crate) struct EstimatedBands {
    costs: Arc<EstimatedDrawCosts>,
    source: u64,
    size: (u32, u32),
    // Where the next band starts.
    at: (u32, u32),
    share: Share,
    // The pixels of the last band.
    pixels: u64,
    bands: u32,
    time: Duration,
}

impl EstimatedBands {
    // The bands of a picture whose whole draw goes into `submits`. `known` is
    // the share after the last painting of the shader.
    pub(crate) fn new(
        costs: Arc<EstimatedDrawCosts>,
        (source, size): (u64, (u32, u32)),
        submits: u32,
        known: Option<Share>,
    ) -> Self {
        let pixels = u64::from(size.0) * u64::from(size.1);
        let first = pixels / u64::from(submits) / BANDS_A_SUBMIT;
        Self {
            costs,
            source,
            size,
            at: (0, 0),
            share: known.unwrap_or_else(|| Share::of(first)),
            pixels: 0,
            bands: 0,
            time: Duration::ZERO,
        }
    }

    // The next band of about `pixels`: whole rows, or a part of a strip.
    fn cut(&mut self, pixels: u64) -> (u32, u32, u32, u32) {
        let ((width, height), (x, y)) = (self.size, self.at);
        let left = height - y;
        let strip = left.min(STRIP_ROWS);
        let rows = u32::try_from(pixels / u64::from(width)).unwrap_or(u32::MAX);
        if x == 0 && rows >= strip {
            // The GPU shades two rows at a time.
            let rows = if rows >= left { left } else { rows & !1 };
            self.at = (0, y + rows);
            return (0, y, width, rows);
        }
        let columns = u32::try_from(pixels / u64::from(strip)).unwrap_or(u32::MAX);
        let columns = (columns.max(2) & !1).min(width - x);
        self.at = if x + columns == width {
            (0, y + strip)
        } else {
            (x + columns, y)
        };
        (x, y, columns, strip)
    }
}

impl DrawBands for EstimatedBands {
    fn next(&mut self, page: PageMotion) -> Option<(u32, u32, u32, u32)> {
        if self.at.1 >= self.size.1 {
            if self.costs.keep_share(self.source, self.share) {
                log::info!(
                    "[heavy draw] shader {:x} painted in {} bands of {:.0} ms in all",
                    self.source,
                    self.bands,
                    self.time.as_secs_f64() * 1000.0,
                );
            }
            return None;
        }
        let pixels = self.share.next(page);
        let band = self.cut(pixels);
        self.pixels = u64::from(band.2) * u64::from(band.3);
        self.bands += 1;
        Some(band)
    }

    fn learn(&mut self, time: BandTime) -> Option<Vec<u8>> {
        self.time += time.done;
        if time.late == 0 {
            self.share.grow(self.pixels);
        } else {
            self.share.shrink(self.pixels, time.late);
        }
        self.costs.learn_band(self.source, self.pixels, time)
    }
}
