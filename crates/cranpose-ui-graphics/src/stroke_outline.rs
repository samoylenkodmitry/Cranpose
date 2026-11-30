// The outline of what a stroke's lines cover, as closed contours that all
// turn one way: a non-zero fill of them covers each point once, so a
// translucent stroke drawn as that fill shows no darker overlap where its
// lines meet.

use std::f32::consts::{PI, TAU};

use crate::{
    PathContour, Point, Stroke, StrokeCap, StrokeJoin, stroke::LineGeometry,
    vector_path::FLATTEN_TOLERANCE, whole::to_i32,
};

// The most points a disc at a round end takes. Discs take an even count, so
// no edge of one stands upright, which a fill's slices cannot follow.
const MAX_DISC_POINTS: usize = 64;

// Default miter limit (matches Compose / Skia): miter ratio <= 4.0, so
// 1 + dot >= 2 / 4^2 = 0.125.
const MIN_MITER_DENOM: f32 = 2.0 / 16.0;

#[derive(Debug, Default)]
pub(crate) struct StrokeOutline {
    // The contours, the first `used` of them this outline's: the rest keep
    // their room for the next.
    contours: Vec<PathContour>,
    used: usize,
    // The center of the last disc: the lines on both sides of a round join
    // each end at its disc.
    last_disc: Option<Point>,
    // Reused scratch buffers for building one joined open-polyline ribbon.
    pos_side: Vec<Point>,
    neg_side: Vec<Point>,
}

impl StrokeOutline {
    pub(crate) const fn new() -> Self {
        Self {
            contours: Vec::new(),
            used: 0,
            last_disc: None,
            pos_side: Vec::new(),
            neg_side: Vec::new(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.used = 0;
        self.last_disc = None;
    }

    pub(crate) fn contours(&self) -> &[PathContour] {
        &self.contours[..self.used]
    }

    // Builds one joined closed ribbon contour for an open polyline, using the
    // same winding direction as `add_line` and `add_disc`. Joining segments
    // into one ribbon avoids overlapping quads and interior upright edges, so
    // `PathSlicer` slices translucent polylines directly into GPU trapezoids.
    pub(crate) fn add_polyline(&mut self, points: &[Point], stroke: Stroke) {
        let half = stroke.half_width();
        if half <= 0.0 || !half.is_finite() || points.is_empty() {
            return;
        }
        let mut iter = points.iter().copied();
        let Some(first) = iter.next() else {
            return;
        };
        if !(first.x.is_finite() && first.y.is_finite()) {
            return;
        }

        // Track the current and previous non-degenerate segments in one pass
        // without allocating an intermediate point list.
        let mut prev_seg: Option<Segment> = None;
        let mut first_seg: Option<Segment> = None;
        let mut prev_pt = first;
        self.pos_side.clear();
        self.neg_side.clear();

        for pt in iter {
            if !(pt.x.is_finite() && pt.y.is_finite()) {
                return;
            }
            if pt == prev_pt {
                continue;
            }
            let Some(seg) = Segment::new(prev_pt, pt, half) else {
                continue;
            };
            prev_pt = pt;
            match prev_seg {
                None => {
                    first_seg = Some(seg);
                    let start = cap_offset(seg.start, seg.tangent, -1.0, stroke.cap, half);
                    self.pos_side.push(offset(start, seg.across));
                    self.neg_side.push(start - seg.across);
                }
                Some(prev) => {
                    push_join(
                        &mut self.pos_side,
                        &mut self.neg_side,
                        prev,
                        seg,
                        stroke.join,
                        half,
                    );
                }
            }
            prev_seg = Some(seg);
        }

        let Some(last) = prev_seg else {
            // Degenerate zero-length contour: round or square caps still paint.
            self.add_line(LineGeometry::new(first, first, stroke));
            return;
        };
        self.finish_polyline(first_seg.unwrap_or(last), last, stroke.cap, half);
    }

    fn finish_polyline(&mut self, first_seg: Segment, last: Segment, cap: StrokeCap, half: f32) {
        let end = cap_offset(last.end, last.tangent, 1.0, cap, half);
        self.pos_side.push(offset(end, last.across));
        self.neg_side.push(end - last.across);

        let pos_len = self.pos_side.len();
        let neg_len = self.neg_side.len();
        let contour = next_contour_in(&mut self.contours, &mut self.used);
        contour.reserve(pos_len + neg_len + 8);
        contour.extend_from_slice(&self.pos_side);
        if cap == StrokeCap::Round {
            push_arc(contour, last.end, last.across, neg(last.across), half, -1.0);
        }
        contour.extend(self.neg_side.iter().copied().rev());
        if cap == StrokeCap::Round {
            push_arc(
                contour,
                first_seg.start,
                neg(first_seg.across),
                first_seg.across,
                half,
                -1.0,
            );
        }
    }

    // Adds what `line` covers as `LineRun::push` draws it: its body, pushed
    // out half the width past each square end, and a disc at each round end.
    pub(crate) fn add_line(&mut self, line: LineGeometry) {
        if line.is_degenerate() {
            return;
        }
        let half = line.half_width;
        if line.start != line.end || line.cap == StrokeCap::Square {
            let along = line.frame().direction;
            let reach = if line.cap == StrokeCap::Square {
                half
            } else {
                0.0
            };
            let (across_x, across_y) = (-along.y * half, along.x * half);
            let start = Point::new(
                line.start.x - along.x * reach,
                line.start.y - along.y * reach,
            );
            let end = Point::new(line.end.x + along.x * reach, line.end.y + along.y * reach);
            self.next_contour().extend([
                Point::new(start.x + across_x, start.y + across_y),
                Point::new(end.x + across_x, end.y + across_y),
                Point::new(end.x - across_x, end.y - across_y),
                Point::new(start.x - across_x, start.y - across_y),
            ]);
        }
        if line.cap == StrokeCap::Round {
            self.add_disc(line.start, half);
            self.add_disc(line.end, half);
        }
    }

    // A disc's polygon, within the tolerance curves flatten to, turning the
    // way a line's body does.
    fn add_disc(&mut self, center: Point, radius: f32) {
        if self.last_disc == Some(center) {
            return;
        }
        self.last_disc = Some(center);
        let count = disc_points(radius);
        let (sin, cos) = (TAU / count as f32).sin_cos();
        let (mut x, mut y) = (radius, 0.0_f32);
        let points = self.next_contour();
        for _ in 0..count {
            points.push(Point::new(center.x + x, center.y + y));
            (x, y) = (x * cos + y * sin, y * cos - x * sin);
        }
    }

    // The points of a new closed contour, empty, in the room an earlier
    // outline left.
    fn next_contour(&mut self) -> &mut Vec<Point> {
        next_contour_in(&mut self.contours, &mut self.used)
    }
}

fn next_contour_in<'a>(contours: &'a mut Vec<PathContour>, used: &mut usize) -> &'a mut Vec<Point> {
    if *used == contours.len() {
        contours.push(PathContour {
            points: Vec::new(),
            closed: true,
        });
    }
    *used += 1;
    let points = &mut contours[*used - 1].points;
    points.clear();
    points
}

#[derive(Clone, Copy)]
struct Segment {
    start: Point,
    end: Point,
    tangent: Point,
    across: Point,
    length: f32,
}

impl Segment {
    fn new(start: Point, end: Point, half: f32) -> Option<Self> {
        let delta = end - start;
        let length = delta.distance();
        if length <= 0.0 || !length.is_finite() {
            return None;
        }
        let tangent = Point::new(delta.x / length, delta.y / length);
        let across = Point::new(-tangent.y * half, tangent.x * half);
        Some(Self {
            start,
            end,
            tangent,
            across,
            length,
        })
    }
}

fn cap_offset(point: Point, tangent: Point, dir: f32, cap: StrokeCap, half: f32) -> Point {
    if cap == StrokeCap::Square {
        Point::new(
            point.x + tangent.x * dir * half,
            point.y + tangent.y * dir * half,
        )
    } else {
        point
    }
}

fn offset(a: Point, b: Point) -> Point {
    Point::new(a.x + b.x, a.y + b.y)
}

fn neg(a: Point) -> Point {
    Point::new(-a.x, -a.y)
}

fn push_join(
    pos_side: &mut Vec<Point>,
    neg_side: &mut Vec<Point>,
    prev: Segment,
    next: Segment,
    join: StrokeJoin,
    half: f32,
) {
    let pivot = next.start;
    let dot = prev.tangent.x * next.tangent.x + prev.tangent.y * next.tangent.y;
    let cross = prev.tangent.x * next.tangent.y - prev.tangent.y * next.tangent.x;
    if cross.abs() <= 1.0e-6 && dot > 0.0 {
        pos_side.push(offset(pivot, next.across));
        neg_side.push(pivot - next.across);
        return;
    }

    let denom = 1.0 + dot;
    let miter = (denom > 1.0e-5).then(|| {
        Point::new(
            (prev.across.x + next.across.x) / denom,
            (prev.across.y + next.across.y) / denom,
        )
    });

    // `cross < 0`: pos_side (+across) is outer, neg_side (-across) is inner.
    // `cross > 0`: neg_side (-across) is outer, pos_side (+across) is inner.
    let (outer, inner, outer_a0, outer_a1, outer_m, arc_dir) = if cross < 0.0 {
        (
            pos_side,
            neg_side,
            prev.across,
            next.across,
            miter,
            -1.0_f32,
        )
    } else {
        (
            neg_side,
            pos_side,
            neg(prev.across),
            neg(next.across),
            miter.map(neg),
            1.0_f32,
        )
    };

    if join == StrokeJoin::Miter
        && denom >= MIN_MITER_DENOM
        && let Some(m) = outer_m
    {
        outer.push(offset(pivot, m));
    } else {
        outer.push(offset(pivot, outer_a0));
        if join == StrokeJoin::Round {
            push_arc(outer, pivot, outer_a0, outer_a1, half, arc_dir);
        }
        outer.push(offset(pivot, outer_a1));
    }

    // On the inner side, use the exact miter intersection when it stays
    // within both adjacent segments; otherwise bevel across the corner.
    let inner_fits = denom > 1.0e-5 && half * cross.abs() / denom <= prev.length.min(next.length);
    if inner_fits && let Some(m) = outer_m {
        inner.push(pivot - m);
    } else {
        inner.push(pivot - outer_a0);
        inner.push(pivot - outer_a1);
    }
}

// Appends strictly interior points along the circular arc of `radius` around
// `center` from offset `from` to `to`, sweeping by `arc_dir` (+1 clockwise in
// y-down, -1 counter-clockwise).
fn push_arc(
    out: &mut Vec<Point>,
    center: Point,
    from: Point,
    to: Point,
    radius: f32,
    arc_dir: f32,
) {
    let start_angle = from.y.atan2(from.x);
    let end_angle = to.y.atan2(to.x);
    let mut sweep = (end_angle - start_angle) * arc_dir;
    while sweep <= 0.0 {
        sweep += TAU;
    }
    if sweep > TAU - 1.0e-4 {
        return;
    }
    let full = disc_points(radius) as f32;
    let steps = usize::try_from(to_i32(((sweep / TAU) * full).ceil()))
        .map_or(1, |count| count.clamp(1, MAX_DISC_POINTS));
    if steps <= 1 {
        return;
    }
    let step = (sweep / steps as f32) * arc_dir;
    let (sin, cos) = step.sin_cos();
    let (mut x, mut y) = (from.x, from.y);
    for _ in 1..steps {
        (x, y) = (x * cos - y * sin, x * sin + y * cos);
        out.push(Point::new(center.x + x, center.y + y));
    }
}

// The even count of points that keeps a disc of `radius` within the
// flattening tolerance of its circle.
fn disc_points(radius: f32) -> usize {
    let cos = 1.0 - FLATTEN_TOLERANCE / radius;
    let needed = if cos > -1.0 {
        to_i32((PI / cos.acos()).ceil())
    } else {
        0
    };
    (usize::try_from(needed).map_or(4, |count| count.clamp(4, MAX_DISC_POINTS)) + 1) & !1
}
