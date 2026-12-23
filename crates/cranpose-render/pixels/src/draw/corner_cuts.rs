//! The corners of rounded fills: which pixels the arc of a corner cuts, and
//! the share of each that the fill covers. A screen draws the same corner many
//! times, so a corner worked out once stays for the fills that follow.

use std::{cell::RefCell, ops::Range, rc::Rc};

use super::{shape_sdf, unit_byte};

// The steps of a pixel on which the edges and the radii of a fill lie.
pub(super) const STEPS: i32 = 256;

// A corner whose arc lies to the upper left of its centre. The other corners
// of a fill are this one in a mirror. Lengths are steps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CornerShape {
    pub(super) radius: i32,
    // How far the straight edges lie past the start of the corner's first
    // pixel.
    pub(super) left: i32,
    pub(super) top: i32,
}

impl CornerShape {
    // How many columns and how many rows have their pixels' centres before the
    // centre of the arc or on it, where the arc of a disc is at its top.
    pub(super) fn size(self) -> (i32, i32) {
        let pixels = |centre: i32| (centre + STEPS / 2).div_euclid(STEPS);
        (
            pixels(self.left + self.radius),
            pixels(self.top + self.radius),
        )
    }

    // How far the centre of the pixel lies before the centre of the arc.
    fn before_centre(self, column: i32, row: i32) -> (i64, i64) {
        let along = |edge: i32, pixel: i32| {
            i64::from(edge + self.radius)
                - i64::from(pixel) * i64::from(STEPS)
                - i64::from(STEPS / 2)
        };
        (along(self.left, column), along(self.top, row))
    }

    // Whether the arc leaves the pixel whole.
    pub(super) fn holds(self, column: i32, row: i32) -> bool {
        let (across, down) = self.before_centre(column, row);
        let reach = i64::from(self.radius - STEPS / 2);
        across < 0 || down < 0 || (reach >= 0 && across * across + down * down <= reach * reach)
    }

    // The share, of 255, that the arc leaves of a pixel of the corner.
    fn share(self, column: i32, row: i32) -> u8 {
        let (across, down) = self.before_centre(column, row);
        let radius = i64::from(self.radius);
        let square = across * across + down * down;
        // The distance past the arc from the difference of the squares, which
        // is exact.
        let past = (square - radius * radius) as f32 / ((square as f32).sqrt() + radius as f32);
        unit_byte(shape_sdf::coverage_for_distance(past / STEPS as f32))
    }
}

// The first pixel whose centre does not lie before `edge`.
pub(super) fn first_pixel(edge: i32) -> i32 {
    (edge + STEPS / 2 - 1).div_euclid(STEPS)
}

// A row of a corner: its first cut pixel, the first pixel that is whole, and
// where the shares of the pixels between them start.
#[derive(Clone, Copy)]
struct RowCuts {
    cut: u16,
    whole: u16,
    shares: u32,
}

// The pixels that the arc of a corner cuts.
#[derive(Default)]
pub(super) struct CornerCuts {
    rows: Vec<RowCuts>,
    // The shares of a row's cut pixels, from the one next to the whole pixels
    // outwards.
    shares: Vec<u8>,
}

impl CornerCuts {
    // The cuts of the pixels of `columns` in `rows`. The table counts both
    // from the start of its ranges.
    pub(super) fn within(shape: CornerShape, columns: Range<i32>, rows: Range<i32>) -> Self {
        let mut cuts = Self::default();
        cuts.work_out(shape, columns, rows);
        cuts
    }

    fn work_out(&mut self, shape: CornerShape, columns: Range<i32>, rows: Range<i32>) {
        self.rows.clear();
        self.shares.clear();
        let (width, height) = shape.size();
        let first = columns.start.max(first_pixel(shape.left));
        let place = |column: i32| u16::try_from(column - columns.start).unwrap_or(u16::MAX);
        // Each row reaches as far out as the row above it or farther.
        let mut whole = columns.end.min(width).max(first);
        for row in rows.start..rows.end.min(height) {
            let share = |column: i32| shape.share(column, row);
            while whole > first && share(whole - 1) == 255 {
                whole -= 1;
            }
            let start = self.shares.len();
            let cuts = (first..whole)
                .rev()
                .map(share)
                .take_while(|&share| share > 0);
            self.shares.extend(cuts);
            self.rows.push(RowCuts {
                cut: place(whole) - (self.shares.len() - start) as u16,
                whole: place(whole),
                shares: start as u32,
            });
        }
    }

    // The first cut pixel of the row, the first whole one, and the shares of
    // those between them.
    #[inline]
    pub(super) fn row(&self, row: i32) -> Option<(i32, i32, &[u8])> {
        let cuts = self.rows.get(usize::try_from(row).ok()?)?;
        let (cut, whole) = (i32::from(cuts.cut), i32::from(cuts.whole));
        let start = cuts.shares as usize;
        let shares = self.shares.get(start..start + (whole - cut) as usize)?;
        Some((cut, whole, shares))
    }
}

// The corners a renderer keeps. A screen has a few radii, and the parts of a
// list that scrolls lie at a few fractions of a pixel.
const KEPT_CORNERS: usize = 32;

// The largest radius whose corner is kept, in pixels: about 11 KB.
const KEPT_RADIUS: i32 = 1024;

// The corners drawn lately. A new corner takes the place of the oldest.
#[derive(Default)]
pub(crate) struct CornerTables {
    kept: RefCell<KeptCorners>,
}

#[derive(Default)]
struct KeptCorners {
    shapes: Vec<CornerShape>,
    cuts: Vec<Rc<CornerCuts>>,
    oldest: usize,
}

impl CornerTables {
    // The cuts of a whole corner, or none for one too large to keep.
    pub(super) fn cuts(&self, shape: CornerShape) -> Option<Rc<CornerCuts>> {
        if shape.radius > KEPT_RADIUS * STEPS {
            return None;
        }
        let kept = &mut *self.kept.borrow_mut();
        let known = kept.shapes.iter().position(|known| *known == shape);
        let place = known.unwrap_or_else(|| kept.add(shape));
        Some(Rc::clone(&kept.cuts[place]))
    }
}

impl KeptCorners {
    // Works out the corner and gives its place.
    fn add(&mut self, shape: CornerShape) -> usize {
        let (width, height) = shape.size();
        if self.cuts.len() < KEPT_CORNERS {
            self.shapes.push(shape);
            self.cuts
                .push(Rc::new(CornerCuts::within(shape, 0..width, 0..height)));
            return self.cuts.len() - 1;
        }
        let place = self.oldest;
        self.oldest = (place + 1) % KEPT_CORNERS;
        self.shapes[place] = shape;
        // The room of the oldest corner serves the new one, unless the fill
        // that takes this corner has just taken the oldest.
        match Rc::get_mut(&mut self.cuts[place]) {
            Some(cuts) => cuts.work_out(shape, 0..width, 0..height),
            None => self.cuts[place] = Rc::new(CornerCuts::within(shape, 0..width, 0..height)),
        }
        place
    }
}
