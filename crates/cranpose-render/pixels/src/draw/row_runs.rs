//! Which pixels of a row a shape can cover: the runs a fill, a stroke or an
//! arc band paints, before the coverage of each pixel in them.

use std::cell::Cell;

use cranpose_render_common::shape_sdf;
use cranpose_ui_graphics::{
    ArcGeometry, CornerRadii, LineFrame, LineGeometry, Point, Rect, StrokeJoin, whole,
};

/// How far from a band's edge a pixel centre still takes ink: the
/// antialiasing reaches half a pixel, and the rest is room for the rounding
/// in the distance functions.
pub(super) const INK_REACH: f32 = 0.5 + 1.0 / 64.0;

/// The pixels of one row worth testing, as two runs `start..end`: the band on
/// either side of a hole. A run with `start >= end` is empty.
pub(super) type RowRuns = [(i32, i32); 2];

pub(super) const NO_RUN: (i32, i32) = (0, 0);

/// The pixels whose centres lie within `half` of `centre`, cut to
/// `min..max`.
fn run_within(centre: f32, half: f32, min: i32, max: i32) -> (i32, i32) {
    let start = whole::to_i32(whole::ceil(centre - half - 0.5)).max(min);
    let end = (whole::to_i32(whole::floor(centre + half - 0.5)) + 1).min(max);
    (start, end)
}

/// `run` without the pixels whose centres lie in `from..=to`.
fn runs_around(run: (i32, i32), from: f32, to: f32) -> RowRuns {
    let first = whole::to_i32(whole::ceil(from - 0.5));
    let last = whole::to_i32(whole::floor(to - 0.5));
    if first > last {
        return [run, NO_RUN];
    }
    [(run.0, run.1.min(first)), (run.0.max(last + 1), run.1)]
}

// The rows of a stroked segment that can take ink: the pixels whose centres
// lie within the half width of the segment's line, and within its half
// length and cap of its midpoint along it, each grown by `INK_REACH`. The
// reciprocals of the direction are worked out once for the segment, so a
// row multiplies where it would divide.
pub(super) struct LineRows {
    center: Point,
    direction: Point,
    across: Band,
    along: Band,
}

// The offsets `dx` for which `|dx * slope + offset|` is at most `reach`, with
// the reciprocal of the slope: `None` for a zero slope.
struct Band {
    inverse: Option<f32>,
    reach: f32,
}

impl Band {
    fn new(slope: f32, reach: f32) -> Self {
        Self {
            inverse: (slope != 0.0).then(|| 1.0 / slope),
            reach,
        }
    }

    // Every offset when the slope is zero and the offset within reach, none
    // when it is not.
    fn offsets(&self, offset: f32) -> Option<(f32, f32)> {
        let Some(inverse) = self.inverse else {
            return (offset.abs() <= self.reach).then_some((f32::NEG_INFINITY, f32::INFINITY));
        };
        let (first, second) = (
            (-self.reach - offset) * inverse,
            (self.reach - offset) * inverse,
        );
        Some((first.min(second), first.max(second)))
    }
}

impl LineRows {
    pub(super) fn new(line: &LineGeometry, frame: &LineFrame) -> Self {
        let direction = frame.direction;
        Self {
            center: frame.center,
            direction,
            across: Band::new(direction.y, line.half_width + INK_REACH),
            along: Band::new(
                direction.x,
                frame.half_length + line.cap_reach() + INK_REACH,
            ),
        }
    }

    pub(super) fn runs(&self, y: f32, min_x: i32, max_x: i32) -> RowRuns {
        let dy = y - self.center.y;
        // A pixel centre `dx` right of the midpoint lies `dx * direction.y -
        // dy * direction.x` across the line and `dx * direction.x + dy *
        // direction.y` along it.
        let across = self.across.offsets(-dy * self.direction.x);
        let along = self.along.offsets(dy * self.direction.y);
        let (Some(across), Some(along)) = (across, along) else {
            return [NO_RUN, NO_RUN];
        };
        let (low, high) = (across.0.max(along.0), across.1.min(along.1));
        if low.is_nan() || high.is_nan() || low > high {
            return [NO_RUN, NO_RUN];
        }
        let run = run_within(
            self.center.x + (low + high) * 0.5,
            (high - low) * 0.5,
            min_x,
            max_x,
        );
        [run, NO_RUN]
    }
}

/// The row of an arc that can take ink. Every point of the band, caps
/// included, lies between the inner and the outer radius, so the row stops at
/// the outer circle and skips the inner one.
pub(super) fn arc_row_runs(arc: &ArcGeometry, y: f32, min_x: i32, max_x: i32) -> RowRuns {
    let dy = y - arc.center.y;
    let outer = arc.outer_radius + INK_REACH;
    let reach = outer * outer - dy * dy;
    if reach.is_nan() || reach <= 0.0 {
        return [NO_RUN, NO_RUN];
    }
    let run = run_within(arc.center.x, reach.sqrt(), min_x, max_x);
    let inner = arc.inner_radius - INK_REACH;
    let hole = inner * inner - dy * dy;
    if inner <= 0.0 || hole.is_nan() || hole <= 0.0 {
        return [run, NO_RUN];
    }
    let hole = hole.sqrt();
    runs_around(run, arc.center.x - hole, arc.center.x + hole)
}

/// The row of a stroked rounded rect that can take ink: inside the outer edge
/// grown by `INK_REACH`, and outside the part of the hole that lies at least
/// `INK_REACH` inside the inner edge. Both edges are the rounded boxes
/// `shape_sdf::sdf_stroked_rounded_rect` measures, taken on each side of the
/// centre with that side's corner radius.
pub(super) fn stroke_row_runs(
    rect: Rect,
    radii: Option<CornerRadii>,
    half_width: f32,
    join: StrokeJoin,
    y: f32,
    min_x: i32,
    max_x: i32,
) -> RowRuns {
    let half_width = half_width.max(0.0);
    let half_size = (rect.width * 0.5, rect.height * 0.5);
    let geometry = (
        (half_size.0 - half_width).max(0.0),
        (half_size.1 - half_width).max(0.0),
    );
    let outer = (geometry.0 + half_width, geometry.1 + half_width);
    let inner = (
        (geometry.0 - half_width).max(0.0),
        (geometry.1 - half_width).max(0.0),
    );
    let centre_x = rect.x + half_size.0;
    let local_y = (y - (rect.y + half_size.1)).abs();
    if !(local_y.is_finite() && centre_x.is_finite()) {
        return [(min_x, max_x), NO_RUN];
    }
    let radii = radii.unwrap_or_default();
    let (left, right) = if y - (rect.y + half_size.1) > 0.0 {
        (radii.bottom_left, radii.bottom_right)
    } else {
        (radii.top_left, radii.top_right)
    };
    // How far from the centre the grown outer edge reaches on one side;
    // `None` when the row passes outside it.
    let ink_reach = |radius: f32| {
        let radius = if join != StrokeJoin::Round && radius < 0.0001 {
            0.0
        } else {
            radius + half_width
        };
        let qy = local_y - outer.1 + radius;
        let grown = radius + INK_REACH;
        if qy.is_nan() || qy >= grown {
            return None;
        }
        Some(if qy <= 0.0 {
            outer.0 + INK_REACH
        } else {
            outer.0 - radius + (grown * grown - qy * qy).max(0.0).sqrt()
        })
    };
    // How far from the centre the hole is empty on one side, if it is.
    let empty_reach = |radius: f32| {
        let radius = (radius - half_width).max(0.0);
        let qy = local_y - inner.1 + radius;
        if qy.is_nan() || qy > radius - INK_REACH {
            return None;
        }
        let reach = if qy <= 0.0 {
            inner.0 - INK_REACH
        } else {
            let span = (radius - INK_REACH) * (radius - INK_REACH) - qy * qy;
            inner.0 - radius + span.max(0.0).sqrt()
        };
        (reach >= 0.0).then_some(reach)
    };
    // A side the row misses still keeps the centre's own column, which
    // belongs to the left side.
    let run = match (ink_reach(left), ink_reach(right)) {
        (None, None) => return [NO_RUN, NO_RUN],
        (left, right) => {
            let from = centre_x - left.unwrap_or(0.0);
            let to = centre_x + right.unwrap_or(0.0);
            let start = whole::to_i32(whole::ceil(from - 0.5)).max(min_x);
            let end = (whole::to_i32(whole::floor(to - 0.5)) + 1).min(max_x);
            (start, end)
        }
    };
    match (empty_reach(left), empty_reach(right)) {
        (Some(left), Some(right)) => runs_around(run, centre_x - left, centre_x + right),
        (Some(left), None) => runs_around(run, centre_x - left, centre_x),
        // The right side starts past the centre: the centre's own column
        // belongs to the left one.
        (None, Some(right)) => runs_around(run, centre_x + 1.0 / 64.0, centre_x + right),
        (None, None) => [run, NO_RUN],
    }
}

// The run from `start` to `end`, or none when no pixel lies between.
fn run_between(start: i32, end: i32) -> (i32, i32) {
    if start < end { (start, end) } else { NO_RUN }
}

// How far from a corner's arc the centre of a pixel that the arc cuts lies.
const EDGE_REACH: f32 = 0.5;

// From this radius on a series gives the distance from an arc.
const SERIES_RADIUS: f32 = 4.0;

// `length` on the nearest step of 1/256 pixel.
fn settled(length: f32) -> f32 {
    whole::round(length * 256.0) / 256.0
}

// A rounded rect to fill. A corner reaches the rows on the outer side of its
// centre. Its arc moves the end of such a row inwards.
pub(super) struct RoundedFill {
    top: f32,
    bottom: f32,
    left: FillSide,
    // The right side, seen in a mirror: its pixel `x` is the pixel `-1 - x`.
    right: FillSide,
    // How far the right side in the mirror lies to the left of the left side,
    // when the two are alike.
    twin: Option<i32>,
}

// The left side of a rounded fill with the corners at its ends.
struct FillSide {
    // The first pixel whose centre lies past the straight edge.
    edge: i32,
    upper: Arc,
    lower: Arc,
    // The ends of the last row, from where the next row looks for its own.
    last: Cell<SideRun>,
}

// The arc of a corner.
#[derive(Clone, Copy, PartialEq)]
struct Arc {
    centre_x: f32,
    centre_y: f32,
    radius: f32,
    // Half of the curvature: 1 / (2 * radius).
    bend: f32,
    // The squares of the distances from the centre within which a pixel lies
    // in the arc whole, and in part.
    whole: f32,
    part: f32,
}

// Where a row of a side starts: `cut` is the first pixel that the fill covers
// in part, `whole` the first one that it covers whole.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct SideRun {
    cut: i32,
    whole: i32,
}

// The pixels of a row that a rounded fill covers.
#[derive(Clone, Copy)]
pub(super) struct FillRow {
    // The first pixel of the row, and the one after its last.
    pub(super) start: i32,
    pub(super) end: i32,
    // The run within it that the fill covers whole.
    pub(super) whole: (i32, i32),
}

impl Arc {
    fn new(centre_x: f32, centre_y: f32, radius: f32, reach: f32) -> Self {
        Self {
            centre_x,
            centre_y,
            radius,
            bend: 0.5 / radius,
            whole: (radius - reach).max(0.0).powi(2),
            part: (radius + reach).powi(2),
        }
    }

    // The first pixel from `edge` on that lies within the square distance
    // `reach` of the centre on a row whose square distance from it is
    // `along`. A pixel past the centre counts as one. The search starts at
    // `from`, the place of a row nearby.
    #[inline]
    fn first_within(&self, reach: f32, along: f32, from: i32, edge: i32) -> i32 {
        let across = reach - along;
        let within = |x: i32| {
            let to_centre = self.centre_x - (x as f32 + 0.5);
            to_centre <= 0.0 || to_centre * to_centre <= across
        };
        let mut x = from.max(edge);
        while x > edge && within(x - 1) {
            x -= 1;
        }
        while !within(x) {
            x += 1;
        }
        x
    }

    // How much of the pixel `x` the arc covers, one that it cuts on a row
    // whose square distance from the centre is `along`.
    #[inline]
    fn coverage(&self, x: i32, along: f32) -> f32 {
        let square = (self.centre_x - (x as f32 + 0.5)).powi(2) + along;
        let distance = if self.radius < SERIES_RADIUS {
            square.sqrt() - self.radius
        } else {
            // The series of the square root around the radius. A pixel that
            // the arc cuts lies within half a pixel of the arc, so the
            // error stays below 1/1000 pixel.
            let first = (square - self.radius * self.radius) * self.bend;
            let step = first * self.bend;
            first * (1.0 - step * (1.0 - 2.0 * step))
        };
        shape_sdf::coverage_for_distance(distance)
    }
}

impl FillSide {
    // `left` is the straight edge. The radii and rows are those of the upper
    // and the lower corner, `reach` is half the width of the band of pixels
    // that an arc cuts.
    fn new(left: f32, (top, upper): (f32, f32), (bottom, lower): (f32, f32), reach: f32) -> Self {
        let edge = whole::to_i32(whole::ceil(left - 0.5));
        Self {
            edge,
            upper: Arc::new(left + upper, top + upper, upper, reach),
            lower: Arc::new(left + lower, bottom - lower, lower, reach),
            last: Cell::new(SideRun {
                cut: edge,
                whole: edge,
            }),
        }
    }

    // The corner that cuts the row centred at `y`.
    #[inline]
    fn arc(&self, y: f32) -> Option<&Arc> {
        if y < self.upper.centre_y {
            Some(&self.upper)
        } else if y > self.lower.centre_y {
            Some(&self.lower)
        } else {
            None
        }
    }

    #[inline]
    fn row(&self, y: f32) -> SideRun {
        let Some(arc) = self.arc(y) else {
            return SideRun {
                cut: self.edge,
                whole: self.edge,
            };
        };
        let along = (y - arc.centre_y).powi(2);
        let last = self.last.get();
        let cut = arc.first_within(arc.part, along, last.cut, self.edge);
        let run = SideRun {
            cut,
            whole: arc.first_within(arc.whole, along, last.whole, cut),
        };
        self.last.set(run);
        run
    }

    // Whether the side covers the pixel `x` of the row centred at `y` whole.
    fn holds(&self, x: i32, y: f32) -> bool {
        x >= self.edge
            && self.arc(y).is_none_or(|arc| {
                let to_centre = arc.centre_x - (x as f32 + 0.5);
                to_centre <= 0.0 || to_centre * to_centre <= arc.whole - (y - arc.centre_y).powi(2)
            })
    }

    // Calls `paint` with each pixel of `run`, the row centred at `y`, that a
    // corner cuts, and with the share of the pixel that the side covers.
    #[inline]
    fn paint_cut(&self, run: SideRun, y: f32, mut paint: impl FnMut(i32, f32)) {
        if run.cut < run.whole
            && let Some(arc) = self.arc(y)
        {
            let along = (y - arc.centre_y).powi(2);
            for x in run.cut..run.whole {
                paint(x, arc.coverage(x, along));
            }
        }
    }
}

impl RoundedFill {
    // The rounded rect whose rows hold the pixels with their centres in it.
    pub(super) fn new(rect: Rect, radii: &CornerRadii) -> Self {
        Self::with_reach(rect, radii, 0.0)
    }

    // The rounded rect whose rows also hold the pixels that a corner's edge
    // cuts.
    pub(super) fn smooth(rect: Rect, radii: &CornerRadii) -> Self {
        // A kept frame and a full redraw place one shape a float's rounding
        // apart. The coverage of an edge must not show that difference.
        let rect = Rect {
            x: settled(rect.x),
            y: settled(rect.y),
            width: settled(rect.width),
            height: settled(rect.height),
        };
        let radii = CornerRadii {
            top_left: settled(radii.top_left),
            top_right: settled(radii.top_right),
            bottom_right: settled(radii.bottom_right),
            bottom_left: settled(radii.bottom_left),
        };
        Self::with_reach(rect, &radii, EDGE_REACH)
    }

    fn with_reach(rect: Rect, radii: &CornerRadii, reach: f32) -> Self {
        let (top, bottom) = (rect.y, rect.y + rect.height);
        let right = rect.x + rect.width;
        // The centres of alike pixels on the two sides add up to this.
        let sum = rect.x + right;
        let same = |a: f32, b: f32| a.to_bits() == b.to_bits();
        let alike = same(radii.top_left, radii.top_right)
            && same(radii.bottom_left, radii.bottom_right)
            && same(sum, whole::floor(sum));
        Self {
            top,
            bottom,
            left: FillSide::new(
                rect.x,
                (top, radii.top_left),
                (bottom, radii.bottom_left),
                reach,
            ),
            right: FillSide::new(
                -right,
                (top, radii.top_right),
                (bottom, radii.bottom_right),
                reach,
            ),
            twin: alike.then(|| whole::to_i32(sum)),
        }
    }

    // The pixels of the row centred at `y`. The shape is convex, so they form
    // one run. Out of line, so the row loop around a fill stays small enough
    // to keep inline.
    #[inline(never)]
    pub(super) fn row(&self, y: f32) -> FillRow {
        if !(y >= self.top && y <= self.bottom) {
            return FillRow {
                start: 0,
                end: 0,
                whole: NO_RUN,
            };
        }
        let left = self.left.row(y);
        let right = match self.twin {
            Some(sum) => SideRun {
                cut: left.cut.saturating_sub(sum),
                whole: left.whole.saturating_sub(sum),
            },
            None => self.right.row(y),
        };
        // The pixel `x` in the mirror is `-1 - x`, so a side that starts at
        // `x` there ends before `-x`. A side past the last pixel number stays
        // at it.
        let end = right.cut.saturating_neg().max(left.cut);
        FillRow {
            start: left.cut,
            end,
            whole: (
                left.whole.min(end),
                right.whole.saturating_neg().max(left.whole).min(end),
            ),
        }
    }

    // The pixels of the row centred at `y` that lie in the fill whole, within
    // `min_x..max_x`.
    pub(super) fn run(&self, y: f32, min_x: i32, max_x: i32) -> (i32, i32) {
        let (start, end) = self.row(y).whole;
        run_between(start.max(min_x), end.min(max_x))
    }

    // The pixels of the row centred at `y` that a corner's edge cuts, within
    // `min_x..max_x`.
    pub(super) fn cut_runs(&self, y: f32, min_x: i32, max_x: i32) -> RowRuns {
        let row = self.row(y);
        [
            run_between(row.start.max(min_x), row.whole.0.min(max_x)),
            run_between(row.whole.1.max(min_x), row.end.min(max_x)),
        ]
    }

    // The pixels of the row centred at `y` that the fill covers whole or in
    // part, within `min_x..max_x`.
    pub(super) fn covered(&self, y: f32, min_x: i32, max_x: i32) -> RowRuns {
        let row = self.row(y);
        [
            run_between(row.start.max(min_x), row.end.min(max_x)),
            NO_RUN,
        ]
    }

    // How much of the pixel centred at `point`, one that the fill covers whole
    // or in part, the fill covers.
    pub(super) fn coverage(&self, point: Point) -> f32 {
        let x = whole::to_i32(whole::floor(point.x));
        let share = |side: &FillSide, x: i32| match side.arc(point.y) {
            Some(arc) if (x as f32) + 0.5 < arc.centre_x => {
                arc.coverage(x, (point.y - arc.centre_y).powi(2))
            }
            _ => 1.0,
        };
        share(&self.left, x).min(share(&self.right, -1 - x))
    }

    // Calls `paint` with each pixel of `row`, the one centred at `y`, that a
    // corner cuts, and with the share of the pixel that the fill covers.
    #[inline]
    pub(super) fn paint_cut(&self, row: FillRow, y: f32, mut paint: impl FnMut(i32, f32)) {
        let left = SideRun {
            cut: row.start,
            whole: row.whole.0,
        };
        if let Some(sum) = self.twin {
            // The right side has the shares of the left one.
            self.left.paint_cut(left, y, |x, coverage| {
                paint(x, coverage);
                let twin = (sum - 1).saturating_sub(x);
                if twin >= row.whole.1 {
                    paint(twin, coverage);
                }
            });
            return;
        }
        let right = SideRun {
            cut: -row.end,
            whole: -row.whole.1,
        };
        self.left.paint_cut(left, y, &mut paint);
        self.right
            .paint_cut(right, y, |x, coverage| paint(-1 - x, coverage));
    }

    // Whether the fill covers the pixel `x` of the row centred at `y` whole.
    pub(super) fn holds(&self, x: i32, y: f32) -> bool {
        y >= self.top && y <= self.bottom && self.left.holds(x, y) && self.right.holds(-1 - x, y)
    }

    // The first row past the top corners and the first row of the bottom ones,
    // within `min_y..max_y`.
    pub(super) fn corner_rows(&self, min_y: i32, max_y: i32) -> (i32, i32) {
        let above = self.left.upper.centre_y.max(self.right.upper.centre_y);
        let below = self.left.lower.centre_y.min(self.right.lower.centre_y);
        let top = whole::to_i32(whole::ceil(above)).clamp(min_y, max_y);
        let bottom = whole::to_i32(whole::floor(below)).clamp(top, max_y);
        (top, bottom)
    }
}
