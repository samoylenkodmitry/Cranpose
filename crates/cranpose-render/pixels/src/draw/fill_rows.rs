//! The rows of a fill: the run of each that the fill covers whole, and the
//! pixels that its corners cut.

use std::{cell::Cell, ops::Range};

use cranpose_ui_graphics::{CornerRadii, Rect, whole};

use super::{ClipBounds, Pixel, Target};

// The steps of a pixel on which the edges and the radii of a fill lie. A kept
// frame and a full redraw place one shape a float's rounding apart. The
// coverage of an edge must not show that difference.
const STEPS: i32 = 256;

// The sum of any two edges and of a pixel's place still fits an `i32`. In
// pixels this is 2 million.
const FARTHEST: i32 = 1 << 29;

fn steps(length: f32) -> i32 {
    let steps = length * STEPS as f32;
    whole::to_i32(steps + 0.5_f32.copysign(steps)).clamp(-FARTHEST, FARTHEST)
}

// The first pixel whose centre does not lie before `edge`.
fn first_pixel(edge: i32) -> i32 {
    (edge + STEPS / 2 - 1).div_euclid(STEPS)
}

// How far, in pixels, the centre of a pixel lies before `line`. Exact for
// less than 65536 pixels.
fn before(line: i32, pixel: i32) -> f32 {
    (line - pixel * STEPS - STEPS / 2) as f32 * (1.0 / STEPS as f32)
}

// The arc takes less than half a level of a pixel whose centre lies this far
// inside it, and leaves less than that of one as far outside, in pixels.
const SETTLED: f32 = 0.475;

// The smallest radius, in pixels, for which the short series of `Round::share`
// stays within two levels of the exact share.
const SERIES_RADIUS: f32 = 2.0;

// What the radius of a corner gives each of its pixels. The place of a pixel
// is the difference of two squares: that of its centre's distance from the
// centre of the arc, and that of the radius.
#[derive(Clone, Copy)]
struct Round {
    steps: i32,
    radius: f32,
    half_inverse: f32,
    // The places of the last whole pixel and of the first clear one.
    whole: f32,
    clear: f32,
}

impl Round {
    fn new(radius: f32) -> Self {
        let steps = steps(radius);
        let radius = steps as f32 * (1.0 / STEPS as f32);
        let place = |past: f32| (2.0 * radius + past) * past;
        Self {
            steps,
            radius,
            half_inverse: 0.5 / radius,
            whole: if radius > SETTLED {
                place(-SETTLED)
            } else {
                f32::NEG_INFINITY
            },
            clear: place(SETTLED),
        }
    }

    // The share, of 255, that the arc leaves of a pixel at `place`. The
    // distance `d` past the arc solves `d + d²/2r = place/2r`.
    #[inline]
    fn share(&self, place: f32) -> u8 {
        let past = if self.radius >= SERIES_RADIUS {
            let first = place * self.half_inverse;
            let bend = first * self.half_inverse;
            first * (1.0 - bend * (1.0 - 2.0 * bend))
        } else {
            (place + self.radius * self.radius).sqrt() - self.radius
        };
        // The pixel is not whole and not clear, so this lies between 0 and 1.
        let within = 0.5 - past;
        let share = within * within * (3.0 - 2.0 * within);
        whole::to_i32(share * 255.0 + 0.5) as u8
    }
}

// A corner of a rounded rect in the mirror that turns its arc to the upper
// left. The pixel `x` is the pixel `-1 - x` in the mirror.
struct Corner {
    // The centre of the arc in steps.
    centre: (i32, i32),
    round: Round,
    // The first column and the first row whose pixels have their centres past
    // the centre of the arc.
    columns: i32,
    rows: i32,
}

impl Corner {
    // `left` and `top` are the straight edges in the mirror.
    fn new(left: i32, top: i32, round: Round) -> Self {
        let centre = (left + round.steps, top + round.steps);
        let past = |line: i32| (line + STEPS / 2).div_euclid(STEPS);
        Self {
            centre,
            round,
            columns: past(centre.0),
            // No row reaches a corner without an arc.
            rows: if round.steps > 0 {
                past(centre.1)
            } else {
                i32::MIN
            },
        }
    }

    // The part of a pixel's place that its row gives.
    fn row_place(&self, row: i32) -> f32 {
        let down = before(self.centre.1, row);
        (down - self.round.radius) * (down + self.round.radius)
    }

    // Whether the arc leaves the pixel whole.
    fn holds(&self, column: i32, row: i32) -> bool {
        let across = before(self.centre.0, column);
        column >= self.columns
            || row >= self.rows
            || across * across + self.row_place(row) <= self.round.whole
    }
}

// A corner whose arc the rows of a drawing meet in turn.
struct Edge {
    corner: Corner,
    // The columns of the drawing in the mirror of the corner. The first whole
    // pixel of a row is sought among them.
    seen: (i32, i32),
    // The first whole pixel of the row asked last, and how far its centre lies
    // before the centre of the arc. The next row starts there.
    last: Cell<(i32, f32)>,
}

impl Edge {
    // `first` is the column where the first row starts to look.
    fn new(corner: Corner, seen: (i32, i32), first: i32) -> Self {
        let first = first.min(seen.1).max(seen.0);
        let across = before(corner.centre.0, first);
        Self {
            corner,
            seen,
            last: Cell::new((first, across)),
        }
    }

    #[inline]
    fn arc(&self, row: i32) -> Option<Arc<'_>> {
        let corner = &self.corner;
        if row >= corner.rows {
            return None;
        }
        let place = corner.row_place(row);
        let holds = |across: f32| across * across + place <= corner.round.whole;
        let (mut whole, mut across) = self.last.get();
        let end = corner.columns.min(self.seen.1);
        while whole < end && !holds(across) {
            whole += 1;
            across -= 1.0;
        }
        while whole > self.seen.0 && holds(across + 1.0) {
            whole -= 1;
            across += 1.0;
        }
        self.last.set((whole, across));
        Some(Arc {
            round: &corner.round,
            place,
            whole,
            across,
        })
    }
}

// A rounded rect on the steps.
struct PlacedRect {
    // The pixels whose centres its straight edges hold. The left and the upper
    // edge hold a centre that lies on them, the right and the lower one do not:
    // two fills that meet share no pixel.
    straight: ClipBounds,
    // The upper left, the upper right, the lower left and the lower right one.
    corners: [Corner; 4],
}

impl PlacedRect {
    fn new(rect: Rect, radii: &CornerRadii) -> Self {
        let (left, top) = (steps(rect.x), steps(rect.y));
        let (right, bottom) = (steps(rect.x + rect.width), steps(rect.y + rect.height));
        let first = Round::new(radii.top_left);
        let corner = |left: i32, top: i32, radius: f32| {
            let round = if radius == radii.top_left {
                first
            } else {
                Round::new(radius)
            };
            Corner::new(left, top, round)
        };
        Self {
            straight: ClipBounds {
                min_x: first_pixel(left),
                min_y: first_pixel(top),
                max_x: first_pixel(right),
                max_y: first_pixel(bottom),
            },
            corners: [
                corner(left, top, radii.top_left),
                corner(-right, top, radii.top_right),
                corner(left, -bottom, radii.bottom_left),
                corner(-right, -bottom, radii.bottom_right),
            ],
        }
    }
}

// Whether a rounded rect covers every pixel of `window` whole.
pub(super) fn rounded_holds(rect: Rect, radii: &CornerRadii, window: ClipBounds) -> bool {
    let PlacedRect { straight, corners } = PlacedRect::new(rect, radii);
    let columns = [window.min_x, -window.max_x];
    let rows = [window.min_y, -window.max_y];
    straight.holds(window)
        && (0..4).all(|place| corners[place].holds(columns[place % 2], rows[place / 2]))
}

// The arc of a corner in a row.
struct Arc<'a> {
    round: &'a Round,
    // The part of a pixel's place that the row gives.
    place: f32,
    // The first whole pixel in the mirror, and how far its centre lies before
    // the centre of the arc.
    whole: i32,
    across: f32,
}

// A row of a fill within the bounds of its drawing.
pub(super) struct FillRow<'a> {
    // The run that the fill covers whole.
    pub(super) start: i32,
    pub(super) end: i32,
    bounds: (i32, i32),
    // The left arc, and the right one in its mirror.
    arcs: [Option<Arc<'a>>; 2],
}

impl FillRow<'_> {
    // Calls `paint` with the place of each pixel that a corner cuts, with the
    // pixel and with the share of it that the fill covers.
    #[inline]
    pub(super) fn paint_cuts<P: Pixel>(
        &self,
        target: &mut Target<'_, P>,
        py: i32,
        mut paint: impl FnMut(i32, &mut P, u8),
    ) {
        let (min_x, max_x) = self.bounds;
        let pixels = target.row(py, min_x, max_x);
        // The centres of both arcs can lie on one pixel of the row. The left
        // arc paints it.
        let sides = [(min_x, max_x, 0), (-max_x, -self.start, -1)];
        for (arc, (start, end, mirror)) in self.arcs.iter().zip(sides) {
            let Some(Arc {
                round,
                place,
                whole,
                across,
            }) = arc
            else {
                continue;
            };
            // From the whole pixels outwards.
            let mut column = end.min(*whole);
            let mut across = across + (whole - column) as f32;
            while column > start {
                column -= 1;
                across += 1.0;
                let place = across * across + place;
                if place >= round.clear {
                    break;
                }
                let x = column ^ mirror;
                if let Some(pixel) = pixels.get_mut((x - min_x) as usize) {
                    paint(x, pixel, round.share(place));
                }
            }
        }
    }
}

// The rows of a fill within the bounds of its drawing.
pub(super) struct FillRows {
    // The pixels of the drawing that the straight edges hold.
    pub(super) bounds: ClipBounds,
    // The left and the right corner above, and those below.
    corners: Option<[Edge; 4]>,
    // The first row past the upper corners and the first row of the lower
    // ones. The rows between them share one run.
    middle: (i32, i32),
}

impl FillRows {
    // The rows of a rect that covers its bounds.
    pub(super) const fn of_rect(bounds: ClipBounds) -> Self {
        Self {
            bounds,
            corners: None,
            middle: (bounds.min_y, bounds.max_y),
        }
    }

    // The rows of a rounded rect.
    pub(super) fn of_rounded(rect: Rect, radii: &CornerRadii, bounds: ClipBounds) -> Self {
        let PlacedRect { straight, corners } = PlacedRect::new(rect, radii);
        let bounds = ClipBounds {
            min_x: bounds.min_x.max(straight.min_x),
            min_y: bounds.min_y.max(straight.min_y),
            max_x: bounds.max_x.min(straight.max_x),
            max_y: bounds.max_y.min(straight.max_y),
        };
        let [upper_left, upper_right, lower_left, lower_right] = &corners;
        let middle = (
            upper_left.rows.max(upper_right.rows),
            lower_left.rows.max(lower_right.rows).saturating_neg(),
        );
        if middle.0 <= bounds.min_y && middle.1 >= bounds.max_y {
            return Self::of_rect(bounds);
        }
        let (left, right) = ((bounds.min_x, bounds.max_x), (-bounds.max_x, -bounds.min_x));
        let [upper_left, upper_right, lower_left, lower_right] = corners;
        // The arc of an upper corner starts at its centre and that of a lower
        // one ends there.
        let upper = |corner: Corner, seen| {
            let first = corner.columns;
            Edge::new(corner, seen, first)
        };
        let lower = |corner, seen: (i32, i32)| Edge::new(corner, seen, seen.0);
        Self {
            bounds,
            middle,
            corners: Some([
                upper(upper_left, left),
                upper(upper_right, right),
                lower(lower_left, left),
                lower(lower_right, right),
            ]),
        }
    }

    // Whether a corner reaches any of the rows.
    pub(super) const fn has_corners(&self) -> bool {
        self.corners.is_some()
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
            (self.bounds.min_x, self.bounds.max_x),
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
        match &self.corners {
            Some(corners) if py < self.middle.0 || py >= self.middle.1 => {
                self.corner_row(corners, py)
            }
            _ => self.between([None, None]),
        }
    }

    // Out of line, so the row loop around a fill stays small enough to keep
    // inline.
    #[inline(never)]
    fn corner_row<'a>(&self, corners: &'a [Edge; 4], py: i32) -> FillRow<'a> {
        let side = |upper: usize| {
            corners[upper]
                .arc(py)
                .or_else(|| corners[upper + 2].arc(!py))
        };
        self.between([side(0), side(1)])
    }

    // The row between two arcs, the right one in its mirror.
    #[inline]
    fn between<'a>(&self, arcs: [Option<Arc<'a>>; 2]) -> FillRow<'a> {
        let bounds = (self.bounds.min_x, self.bounds.max_x);
        let [left, right] = &arcs;
        let start = left
            .as_ref()
            .map_or(bounds.0, |arc| arc.whole.max(bounds.0));
        let end = right
            .as_ref()
            .map_or(bounds.1, |arc| bounds.1.min(-arc.whole));
        FillRow {
            start,
            end,
            bounds,
            arcs,
        }
    }
}
