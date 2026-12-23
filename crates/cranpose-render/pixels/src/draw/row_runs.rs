//! Which pixels of a row a shape can cover: the runs a fill, a stroke or an
//! arc band paints, before the coverage of each pixel in them.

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

// How far from a corner's arc the centre of a pixel that the arc cuts lies.
const EDGE_REACH: f32 = 0.5;

// `length` on the nearest step of 1/256 pixel.
fn settled(length: f32) -> f32 {
    whole::round(length * 256.0) / 256.0
}

// A rounded rect to fill.
pub(super) struct RoundedFill {
    rect: Rect,
    top_left: Corner,
    top_right: Corner,
    bottom_right: Corner,
    bottom_left: Corner,
}

// A rounded corner: a point in its square, the one between the circle's
// centre and the rect's corner, lies outside when it lies outside the circle,
// whose radius is the corner's plus the fill's spread. A corner without a
// radius has its centre at infinity on the side away from its square, so no
// point lies in the square.
#[derive(Clone, Copy)]
struct Corner {
    centre_x: f32,
    centre_y: f32,
    radius: f32,
    // The square of the radius with the spread.
    reach: f32,
}

// The side of a corner's centre on which its square lies.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl Corner {
    // `square` names the side of its centre on which the corner's square lies.
    fn new(radius: f32, spread: f32, centre_x: f32, centre_y: f32, square: Side) -> Self {
        if radius > 0.0 {
            return Self {
                centre_x,
                centre_y,
                radius,
                reach: (radius + spread).max(0.0).powi(2),
            };
        }
        Self {
            centre_x: if square == Side::Left {
                f32::NEG_INFINITY
            } else {
                f32::INFINITY
            },
            centre_y,
            radius: 0.0,
            reach: 0.0,
        }
    }

    // How far to the side of its centre the circle reaches on the row at `y`.
    fn half_chord(self, y: f32) -> f32 {
        (self.reach - (y - self.centre_y).powi(2)).max(0.0).sqrt()
    }

    // How much of the pixel centred at `x`, `y` in its square the circle covers.
    fn coverage(self, x: f32, y: f32) -> f32 {
        let distance = ((x - self.centre_x).powi(2) + (y - self.centre_y).powi(2)).sqrt();
        shape_sdf::coverage_for_distance(distance - self.radius)
    }
}

impl RoundedFill {
    // The rounded rect whose runs hold the pixels with their centres in it.
    pub(super) fn new(rect: Rect, radii: &CornerRadii) -> Self {
        Self::spread(rect, radii, 0.0)
    }

    // The rounded rect whose runs hold the pixels that lie in it whole, and
    // the one whose runs also hold the pixels that a corner's edge cuts.
    pub(super) fn whole_and_cut(rect: Rect, radii: &CornerRadii) -> (Self, Self) {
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
        (
            Self::spread(rect, &radii, -EDGE_REACH),
            Self::spread(rect, &radii, EDGE_REACH),
        )
    }

    // `spread` moves the arc of each corner outwards.
    fn spread(rect: Rect, radii: &CornerRadii, spread: f32) -> Self {
        let left = rect.x;
        let right = rect.x + rect.width;
        let top = rect.y;
        let bottom = rect.y + rect.height;
        let top_left = Corner::new(
            radii.top_left,
            spread,
            left + radii.top_left,
            top + radii.top_left,
            Side::Left,
        );
        let top_right = Corner::new(
            radii.top_right,
            spread,
            right - radii.top_right,
            top + radii.top_right,
            Side::Right,
        );
        let bottom_right = Corner::new(
            radii.bottom_right,
            spread,
            right - radii.bottom_right,
            bottom - radii.bottom_right,
            Side::Right,
        );
        let bottom_left = Corner::new(
            radii.bottom_left,
            spread,
            left + radii.bottom_left,
            bottom - radii.bottom_left,
            Side::Left,
        );
        Self {
            rect,
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }

    // How much of the pixel centred at `x`, `y` the rounded rect covers, for a
    // pixel of its runs.
    pub(super) fn coverage(&self, x: f32, y: f32) -> f32 {
        let corner = if x < self.top_left.centre_x && y < self.top_left.centre_y {
            self.top_left
        } else if x > self.top_right.centre_x && y < self.top_right.centre_y {
            self.top_right
        } else if x > self.bottom_right.centre_x && y > self.bottom_right.centre_y {
            self.bottom_right
        } else if x < self.bottom_left.centre_x && y > self.bottom_left.centre_y {
            self.bottom_left
        } else {
            return 1.0;
        };
        corner.coverage(x, y)
    }

    // The first row past the top corners and the first row of the bottom ones,
    // within `min_y..max_y`.
    pub(super) fn corner_rows(&self, min_y: i32, max_y: i32) -> (i32, i32) {
        let above = self.top_left.centre_y.max(self.top_right.centre_y);
        let below = self.bottom_left.centre_y.min(self.bottom_right.centre_y);
        let top = whole::to_i32(whole::ceil(above)).clamp(min_y, max_y);
        let bottom = whole::to_i32(whole::floor(below)).clamp(top, max_y);
        (top, bottom)
    }

    // The pixels of this rect's run of the row that `inner`, a run of the
    // row within it, leaves.
    pub(super) fn around(&self, inner: (i32, i32), y: f32, min_x: i32, max_x: i32) -> RowRuns {
        let outer = self.run(y, min_x, max_x);
        if inner.0 < inner.1 {
            [(outer.0, inner.0), (inner.1, outer.1)]
        } else {
            [outer, NO_RUN]
        }
    }

    // Whether the run of the row centred at `y` holds the pixel at `x`.
    pub(super) fn holds(&self, x: i32, y: f32) -> bool {
        self.run(y, x, x + 1) == (x, x + 1)
    }

    // The pixels of the row centred at `y` whose centres lie in the rounded
    // rect, within `min_x..max_x`. The shape is convex, so they form one run
    // between the edges of the row, which an arc moves inwards. Out of line,
    // so the row loop around a fill stays small enough to keep inline.
    #[inline(never)]
    pub(super) fn run(&self, y: f32, min_x: i32, max_x: i32) -> (i32, i32) {
        let rect = self.rect;
        if !(y >= rect.y && y <= rect.y + rect.height) {
            return NO_RUN;
        }
        let (mut left, mut right) = (rect.x, rect.x + rect.width);
        if y < self.top_left.centre_y {
            left = left.max(self.top_left.centre_x - self.top_left.half_chord(y));
        }
        if y > self.bottom_left.centre_y {
            left = left.max(self.bottom_left.centre_x - self.bottom_left.half_chord(y));
        }
        if y < self.top_right.centre_y {
            right = right.min(self.top_right.centre_x + self.top_right.half_chord(y));
        }
        if y > self.bottom_right.centre_y {
            right = right.min(self.bottom_right.centre_x + self.bottom_right.half_chord(y));
        }
        let start = whole::to_i32(whole::ceil(left - 0.5)).max(min_x);
        let end = (whole::to_i32(whole::floor(right - 0.5)) + 1).min(max_x);
        if start < end { (start, end) } else { NO_RUN }
    }
}
