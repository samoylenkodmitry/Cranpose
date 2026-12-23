//! The rows of a fill: the run of each that the fill covers whole, and the
//! pixels that its corners cut.

use std::{ops::Range, rc::Rc};

use cranpose_ui_graphics::{CornerRadii, Rect, whole};

use super::{
    ClipBounds, Pixel, Target,
    corner_cuts::{CornerCuts, CornerShape, CornerTables, STEPS, first_pixel},
};

// Twice this many steps, 8 million pixels, still fit an `i32`.
const FARTHEST: i32 = 1 << 30;

// `length` in whole steps. A kept frame and a full redraw place one shape a
// float's rounding apart. The coverage of an edge must not show that
// difference.
fn steps(length: f32) -> i32 {
    whole::to_i32(whole::round(length * STEPS as f32)).clamp(-FARTHEST, FARTHEST)
}

// A corner of a rounded rect in the mirror that turns its arc to the upper
// left. The pixel `x` is the pixel `-1 - x` in the mirror.
#[derive(Clone, Copy)]
struct PlacedCorner {
    shape: CornerShape,
    column: i32,
    row: i32,
}

// The corner that a fill took last, for the next one.
type LastCorner = Option<(CornerShape, Rc<CornerCuts>)>;

impl PlacedCorner {
    // `left` and `top` are the straight edges in the mirror.
    fn new(left: i32, top: i32, radius: f32) -> Self {
        Self {
            shape: CornerShape {
                radius: steps(radius),
                left: left.rem_euclid(STEPS),
                top: top.rem_euclid(STEPS),
            },
            column: left.div_euclid(STEPS),
            row: top.div_euclid(STEPS),
        }
    }

    // The first row past the corner, before every row without one.
    fn end(&self) -> i32 {
        if self.shape.radius == 0 {
            return -FARTHEST;
        }
        self.row + self.shape.size().1
    }

    // The cuts of the corner for a drawing within `window`, both in the
    // mirror. The corners of most fills are alike, so each one asks `last`
    // first.
    fn cuts(
        self,
        window: ClipBounds,
        tables: &CornerTables,
        last: &mut LastCorner,
    ) -> Option<PlacedCuts> {
        let Self { shape, column, row } = self;
        if shape.radius == 0 {
            return None;
        }
        let kept = match last {
            Some((known, cuts)) if *known == shape => Some(Rc::clone(cuts)),
            _ => tables.cuts(shape),
        };
        if let Some(cuts) = kept {
            *last = Some((shape, Rc::clone(&cuts)));
            return Some(PlacedCuts { cuts, column, row });
        }
        // A corner too large to keep is worked out where it draws.
        let within = |start: i32, end: i32| start.max(0)..end.max(0);
        let columns = within(window.min_x - column, window.max_x - column);
        let rows = within(window.min_y - row, window.max_y - row);
        Some(PlacedCuts {
            column: column + columns.start,
            row: row + rows.start,
            cuts: Rc::new(CornerCuts::within(shape, columns, rows)),
        })
    }
}

// The straight edges of a rounded rect in steps, the right and the lower one
// in a mirror, and its corners: the upper left, the upper right, the lower
// left and the lower right one.
struct PlacedRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    corners: [PlacedCorner; 4],
}

impl PlacedRect {
    fn new(rect: Rect, radii: &CornerRadii) -> Self {
        let (left, top) = (steps(rect.x), steps(rect.y));
        let right = -steps(rect.x + rect.width);
        let bottom = -steps(rect.y + rect.height);
        Self {
            left,
            top,
            right,
            bottom,
            corners: [
                PlacedCorner::new(left, top, radii.top_left),
                PlacedCorner::new(right, top, radii.top_right),
                PlacedCorner::new(left, bottom, radii.bottom_left),
                PlacedCorner::new(right, bottom, radii.bottom_right),
            ],
        }
    }
}

// Whether the corners of a rounded rect leave every pixel of `window` whole.
pub(super) fn corners_hold(rect: Rect, radii: &CornerRadii, window: ClipBounds) -> bool {
    let columns = [window.min_x, -window.max_x];
    let rows = [window.min_y, -window.max_y];
    let corners = PlacedRect::new(rect, radii).corners;
    (0..4).all(|place| {
        let corner = &corners[place];
        let (column, row) = (columns[place % 2], rows[place / 2]);
        corner.shape.holds(column - corner.column, row - corner.row)
    })
}

// The cuts of a corner at their place in the mirror.
struct PlacedCuts {
    cuts: Rc<CornerCuts>,
    column: i32,
    row: i32,
}

// The left side of a fill, or the right one in a mirror.
struct Side {
    // The first pixel whose centre lies past the straight edge.
    edge: i32,
    upper: Option<PlacedCuts>,
    lower: Option<PlacedCuts>,
}

// The pixels of a side in a row: the first that it cuts, the first that it
// leaves whole, and the shares of those between them from the whole pixels
// outwards.
struct SideRow<'a> {
    cut: i32,
    whole: i32,
    shares: &'a [u8],
}

impl Side {
    const fn straight(edge: i32) -> Self {
        Self {
            edge,
            upper: None,
            lower: None,
        }
    }

    #[inline]
    fn row(&self, y: i32) -> SideRow<'_> {
        for (corner, y) in [(&self.upper, y), (&self.lower, !y)] {
            if let Some(corner) = corner
                && let Some((cut, whole, shares)) = corner.cuts.row(y - corner.row)
            {
                return SideRow {
                    cut: corner.column + cut,
                    whole: corner.column + whole,
                    shares,
                };
            }
        }
        SideRow {
            cut: self.edge,
            whole: self.edge,
            shares: &[],
        }
    }
}

// Cut pixels within the bounds of a drawing, from the pixel `start` on.
struct CutRun<'a> {
    start: i32,
    shares: &'a [u8],
}

// A row of a fill within the bounds of its drawing.
pub(super) struct FillRow<'a> {
    // The run that the fill covers whole.
    pub(super) start: i32,
    pub(super) end: i32,
    // The shares of the left pixels go from right to left.
    left: CutRun<'a>,
    right: CutRun<'a>,
}

impl<'a> FillRow<'a> {
    const fn whole((start, end): (i32, i32)) -> Self {
        const NONE: CutRun<'static> = CutRun {
            start: 0,
            shares: &[],
        };
        Self {
            start,
            end,
            left: NONE,
            right: NONE,
        }
    }

    // The row between two sides, the right one in its mirror.
    fn between(left: &SideRow<'a>, right: &SideRow<'a>, bounds: ClipBounds) -> Self {
        let ClipBounds { min_x, max_x, .. } = bounds;
        let (right_whole, right_cut) = (-right.whole, -right.cut);
        let (left_start, left_end) = (left.cut.max(min_x), left.whole.min(right_cut).min(max_x));
        let right_start = right_whole.max(left.whole).max(min_x);
        let right_end = right_cut.min(max_x);
        Self {
            start: left.whole.max(min_x),
            end: right_whole.min(max_x),
            left: CutRun {
                start: left_start,
                shares: shares(left, left.whole - left_end, left.whole - left_start),
            },
            right: CutRun {
                start: right_start,
                shares: shares(right, right_start - right_whole, right_end - right_whole),
            },
        }
    }

    // Whether a corner cuts a pixel of the row.
    pub(super) const fn is_cut(&self) -> bool {
        !self.left.shares.is_empty() || !self.right.shares.is_empty()
    }

    // Calls `paint` with the place of each pixel that a corner cuts, with the
    // pixel and with the share of it that the fill covers.
    #[inline]
    pub(super) fn paint_cuts<P: Pixel>(
        &self,
        target: &mut Target<'_, P>,
        py: i32,
        mut paint: impl FnMut(i32, &mut P, u8),
    ) {
        let CutRun { start, shares } = self.left;
        let end = start + shares.len() as i32;
        let pixels = (start..end).zip(target.row(py, start, end));
        for ((x, pixel), &share) in pixels.rev().zip(shares) {
            paint(x, pixel, share);
        }
        let CutRun { start, shares } = self.right;
        let end = start + shares.len() as i32;
        let pixels = (start..end).zip(target.row(py, start, end));
        for ((x, pixel), &share) in pixels.zip(shares) {
            paint(x, pixel, share);
        }
    }
}

// The shares `from..to` of a side's cut pixels, none when the bounds leave
// none of them.
fn shares<'a>(side: &SideRow<'a>, from: i32, to: i32) -> &'a [u8] {
    let part = usize::try_from(from).ok().zip(usize::try_from(to).ok());
    part.and_then(|(from, to)| side.shares.get(from..to))
        .unwrap_or_default()
}

// The rows of a fill within the bounds of its drawing.
pub(super) struct FillRows {
    bounds: ClipBounds,
    left: Side,
    right: Side,
    // The first row past the upper corners and the first row of the lower
    // ones. The rows between them share one run.
    middle: (i32, i32),
    middle_run: (i32, i32),
}

impl FillRows {
    // The rows of a rect that covers its bounds.
    pub(super) const fn of_rect(bounds: ClipBounds) -> Self {
        Self {
            bounds,
            left: Side::straight(bounds.min_x),
            right: Side::straight(-bounds.max_x),
            middle: (bounds.min_y, bounds.max_y),
            middle_run: (bounds.min_x, bounds.max_x),
        }
    }

    // The rows of a rounded rect.
    pub(super) fn of_rounded(
        rect: Rect,
        radii: &CornerRadii,
        bounds: ClipBounds,
        tables: &CornerTables,
    ) -> Self {
        let placed = PlacedRect::new(rect, radii);
        let (left, right) = (first_pixel(placed.left), first_pixel(placed.right));
        let bounds = ClipBounds {
            min_x: bounds.min_x.max(left),
            min_y: bounds.min_y.max(first_pixel(placed.top)),
            max_x: bounds.max_x.min(-right),
            max_y: bounds.max_y.min(-first_pixel(placed.bottom)),
        };
        let middle = (
            placed.corners[0].end().max(placed.corners[1].end()),
            -placed.corners[2].end().max(placed.corners[3].end()),
        );
        let mut last = None;
        let mut cuts = |place: usize, mirrored: ClipBounds| {
            placed.corners[place].cuts(mirrored, tables, &mut last)
        };
        let ClipBounds {
            min_x,
            min_y,
            max_x,
            max_y,
        } = bounds;
        let window = |(min_x, max_x), (min_y, max_y)| ClipBounds {
            min_x,
            min_y,
            max_x,
            max_y,
        };
        let (columns, rows) = ((min_x, max_x), (min_y, max_y));
        let (columns_back, rows_back) = ((-max_x, -min_x), (-max_y, -min_y));
        let upper_left = cuts(0, window(columns, rows));
        let upper_right = cuts(1, window(columns_back, rows));
        let lower_left = cuts(2, window(columns, rows_back));
        let lower_right = cuts(3, window(columns_back, rows_back));
        Self {
            bounds,
            left: Side {
                edge: left,
                upper: upper_left,
                lower: lower_left,
            },
            right: Side {
                edge: right,
                upper: upper_right,
                lower: lower_right,
            },
            middle,
            middle_run: (min_x, max_x),
        }
    }

    // The rows that the fill reaches.
    pub(super) fn reached(&self) -> Range<i32> {
        self.bounds.min_y..self.bounds.max_y
    }

    // The rows of them that no corner reaches, and the run that each covers.
    pub(super) fn whole(&self) -> (Range<i32>, (i32, i32)) {
        let Range { start, end } = self.reached();
        let first = self.middle.0.clamp(start, end.max(start));
        (
            first..self.middle.1.clamp(first, end.max(first)),
            self.middle_run,
        )
    }

    // The rows of them that a corner reaches.
    pub(super) fn cut(&self) -> impl Iterator<Item = i32> + use<> {
        let Range { start, end } = self.reached();
        let (whole, _) = self.whole();
        (start..whole.start).chain(whole.end..end)
    }

    #[inline]
    pub(super) fn row(&self, py: i32) -> FillRow<'_> {
        if py >= self.middle.0 && py < self.middle.1 {
            return FillRow::whole(self.middle_run);
        }
        self.corner_row(py)
    }

    // Out of line, so the row loop around a fill stays small enough to keep
    // inline.
    #[inline(never)]
    fn corner_row(&self, py: i32) -> FillRow<'_> {
        FillRow::between(&self.left.row(py), &self.right.row(py), self.bounds)
    }
}
