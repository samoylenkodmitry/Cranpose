//! The rows of a fill: the run of each that the fill covers whole, and the
//! pixels that its corners cut.

use std::{cell::Cell, ops::Range};

use cranpose_ui_graphics::{CornerRadii, Rect, whole};

use super::ClipBounds;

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
        // The smooth step from half a pixel before the arc to half a pixel
        // past it. The pixel is not whole and not clear, so this rounds to a
        // byte.
        nearest(127.5 + past * (510.0 * past * past - 382.5)).to_le_bytes()[0]
    }
}

// The whole number next to `value`, which lies between -1 and 2^22: the low
// bits of a float whose steps are whole. Two instructions, and a cast that
// saturates takes six.
fn nearest(value: f32) -> u32 {
    const WHOLE_STEPS: f32 = 12_582_912.0;
    (value + WHOLE_STEPS).to_bits() & 0x003F_FFFF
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

    // The arc in `row`. It cuts nothing from a row past the corner.
    #[inline]
    fn arc(&self, row: i32) -> Arc<'_> {
        let corner = &self.corner;
        let round = &corner.round;
        if row >= corner.rows {
            return Arc {
                round,
                place: 0.0,
                whole: self.seen.0,
                across: 0.0,
            };
        }
        let place = corner.row_place(row);
        let reach = round.whole - place;
        let holds = |across: f32| across * across <= reach;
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
        Arc {
            round,
            place,
            whole,
            across,
        }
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
            let round = if radius.to_bits() == radii.top_left.to_bits() {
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
pub(crate) fn rounded_holds(rect: Rect, radii: &CornerRadii, window: ClipBounds) -> bool {
    let PlacedRect { straight, corners } = PlacedRect::new(rect, radii);
    let columns = [window.min_x, -window.max_x];
    let rows = [window.min_y, -window.max_y];
    straight.holds(window)
        && (0..4).all(|place| corners[place].holds(columns[place % 2], rows[place / 2]))
}

// The arc of a corner in a row.
#[derive(Clone, Copy)]
struct Arc<'a> {
    round: &'a Round,
    // The part of a pixel's place that the row gives.
    place: f32,
    // The first whole pixel in the mirror, and how far its centre lies before
    // the centre of the arc.
    whole: i32,
    across: f32,
}

impl Arc<'_> {
    // Calls `paint` with each column from `start` up to `end`, in the mirror,
    // whose pixel the arc cuts, and with the share of the pixel that the arc
    // leaves. It goes from the whole pixels outwards.
    #[inline]
    fn cuts(&self, (start, end): (i32, i32), mut paint: impl FnMut(i32, u8)) {
        let mut column = end.min(self.whole);
        let mut across = self.across + (self.whole - column) as f32;
        while column > start {
            column -= 1;
            across += 1.0;
            let place = across * across + self.place;
            if place >= self.round.clear {
                break;
            }
            paint(column, self.round.share(place));
        }
    }
}

// The arcs on both sides of a row.
enum Arcs<'a> {
    // The arc on the left. The one on the right is its picture in a mirror in
    // the middle of the drawing.
    Twins(Arc<'a>),
    // The arc on the left, and the one on the right in its mirror.
    Two([Arc<'a>; 2]),
}

// A row of a fill that a corner reaches, within the bounds of its drawing.
pub(super) struct FillRow<'a> {
    // The first column of the drawing, and the one past its last.
    first: i32,
    past: i32,
    // The run that the fill covers whole.
    pub(super) start: i32,
    pub(super) end: i32,
    arcs: Arcs<'a>,
}

impl FillRow<'_> {
    // The run that the fill covers whole, of `pixels`, the row's pixels in the
    // bounds of the drawing.
    #[inline]
    pub(super) fn run<'p, P>(&self, pixels: &'p mut [P]) -> &'p mut [P] {
        let place = |x: i32| (x - self.first).cast_unsigned() as usize;
        pixels
            .get_mut(place(self.start)..place(self.end))
            .unwrap_or_default()
    }

    // Calls `paint` with the place of each of `pixels`, the row's pixels in
    // the bounds of the drawing, that a corner cuts, with the pixel and with
    // the share of it that the fill covers.
    #[inline]
    pub(super) fn paint_cuts<P>(&self, pixels: &mut [P], mut paint: impl FnMut(i32, &mut P, u8)) {
        let mut put = |x: i32, share: u8| {
            if let Some(pixel) = pixels.get_mut((x - self.first).cast_unsigned() as usize) {
                paint(x, pixel, share);
            }
        };
        // The centres of both arcs can lie on one pixel of the row. The left
        // arc paints it.
        match &self.arcs {
            Arcs::Twins(arc) => arc.cuts((self.first, self.past), |x, share| {
                put(x, share);
                let twin = self.first + self.past - 1 - x;
                if twin >= self.start {
                    put(twin, share);
                }
            }),
            Arcs::Two([left, right]) => {
                left.cuts((self.first, self.past), &mut put);
                right.cuts((-self.past, -self.start), |x, share| put(!x, share));
            }
        }
    }
}

// The rows of a fill within the bounds of its drawing.
pub(super) struct FillRows {
    // The pixels of the drawing that the straight edges hold.
    pub(super) bounds: ClipBounds,
    // The rows that no corner reaches. The fill covers each of them from side
    // to side.
    pub(super) whole: Range<i32>,
    // The rows above and below them.
    pub(super) corners: Option<CornerRows>,
}

impl FillRows {
    // The rows of a rect that covers its bounds.
    pub(super) const fn of_rect(bounds: ClipBounds) -> Self {
        Self {
            bounds,
            whole: bounds.min_y..bounds.max_y,
            corners: None,
        }
    }

    // The rows of a rounded rect.
    pub(super) fn of_rounded(rect: Rect, radii: &CornerRadii, bounds: ClipBounds) -> Self {
        let PlacedRect {
            straight,
            mut corners,
        } = PlacedRect::new(rect, radii);
        let bounds = ClipBounds {
            min_x: bounds.min_x.max(straight.min_x),
            min_y: bounds.min_y.max(straight.min_y),
            max_x: bounds.max_x.min(straight.max_x),
            max_y: bounds.max_y.min(straight.max_y),
        };
        // An arc that ends beside the drawing cuts no row of it.
        let sides = [bounds.min_x, -bounds.max_x];
        for (place, corner) in corners.iter_mut().enumerate() {
            if corner.columns <= sides[place % 2] {
                corner.rows = i32::MIN;
            }
        }
        let [upper_left, upper_right, lower_left, lower_right] = &corners;
        let upper = upper_left.rows.max(upper_right.rows);
        let lower = lower_left.rows.max(lower_right.rows).saturating_neg();
        if upper <= bounds.min_y && lower >= bounds.max_y {
            return Self::of_rect(bounds);
        }
        let end = bounds.max_y.max(bounds.min_y);
        let first = upper.clamp(bounds.min_y, end);
        Self {
            whole: first..lower.clamp(first, end),
            corners: Some(CornerRows::new(corners, bounds)),
            bounds,
        }
    }

    // The run of a row that the fill covers whole.
    pub(super) fn run(&self, py: i32) -> (i32, i32) {
        match self.cut_row(py) {
            Some(row) => (row.start, row.end),
            None => (self.bounds.min_x, self.bounds.max_x),
        }
    }

    // The row of the drawing at `py`, where a corner reaches it.
    pub(super) fn cut_row(&self, py: i32) -> Option<FillRow<'_>> {
        let corners = self.corners.as_ref()?;
        (!self.whole.contains(&py)).then(|| corners.row(py))
    }

    // The rows above those that no corner reaches, and the rows below them.
    pub(super) const fn beside(&self) -> [Range<i32>; 2] {
        [
            self.bounds.min_y..self.whole.start,
            self.whole.end..self.bounds.max_y,
        ]
    }
}

// The rows of a fill that its corners reach.
pub(super) struct CornerRows {
    // The first column of the drawing, and the one past its last.
    first: i32,
    past: i32,
    // The upper left, the upper right, the lower left and the lower right one.
    edges: [Edge; 4],
    // Whether the right corners are the left ones in a mirror in the middle of
    // the drawing, as those of a fill between whole pixels are.
    twins: bool,
}

impl CornerRows {
    fn new(corners: [Corner; 4], bounds: ClipBounds) -> Self {
        let (left, right) = ((bounds.min_x, bounds.max_x), (-bounds.max_x, -bounds.min_x));
        let [upper_left, upper_right, lower_left, lower_right] = corners;
        let middle = STEPS * (bounds.min_x + bounds.max_x);
        let alike = |left: &Corner, right: &Corner| {
            left.round.steps == right.round.steps && left.centre.0 - right.centre.0 == middle
        };
        let twins = alike(&upper_left, &upper_right) && alike(&lower_left, &lower_right);
        // The arc of an upper corner starts at its centre and that of a lower
        // one ends there.
        let upper = |corner: Corner, seen| {
            let first = corner.columns;
            Edge::new(corner, seen, first)
        };
        let lower = |corner, seen: (i32, i32)| Edge::new(corner, seen, seen.0);
        Self {
            first: bounds.min_x,
            past: bounds.max_x,
            edges: [
                upper(upper_left, left),
                upper(upper_right, right),
                lower(lower_left, left),
                lower(lower_right, right),
            ],
            twins,
        }
    }

    #[inline]
    pub(super) fn row(&self, py: i32) -> FillRow<'_> {
        let side = |upper: usize| {
            let (upper, lower) = (&self.edges[upper], &self.edges[upper + 2]);
            if py < upper.corner.rows {
                upper.arc(py)
            } else {
                lower.arc(!py)
            }
        };
        let (first, past) = (self.first, self.past);
        let left = side(0);
        let start = left.whole;
        let (end, arcs) = if self.twins {
            (first + past - start, Arcs::Twins(left))
        } else {
            let right = side(1);
            (-right.whole, Arcs::Two([left, right]))
        };
        FillRow {
            first,
            past,
            start,
            end,
            arcs,
        }
    }
}
