// The outline of what a stroke's lines cover, as closed contours that all
// turn one way: a non-zero fill of them covers each point once, so a
// translucent stroke drawn as that fill shows no darker overlap where its
// lines meet.

use std::f32::consts::{PI, TAU};

use crate::{
    PathContour, Point, Stroke, StrokeCap, StrokeJoin,
    float::{at_least, at_most, is_finite_positive},
    vector_path::FLATTEN_TOLERANCE,
    whole::to_i32,
};

// The most points a disc at a round end takes. Discs take an even count, so
// no edge of one stands upright, which a fill's slices cannot follow.
const MAX_DISC_POINTS: usize = 64;

// Default miter limit (matches Compose / Skia): miter ratio <= 4.0, so
// 1 + dot >= 2 / 4^2 = 0.125.
const MIN_MITER_DENOM: f32 = 2.0 / 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContourClosure {
    Open,
    Closed,
}

#[derive(Debug, Default)]
pub(crate) struct StrokeOutline {
    // The contours, the first `used` of them this outline's: the rest keep
    // their room for the next.
    contours: Vec<PathContour>,
    used: usize,
    // Reused scratch buffers for building one joined stroked contour.
    pos_side: Vec<Point>,
    neg_side: Vec<Point>,
}

impl StrokeOutline {
    pub(crate) const fn new() -> Self {
        Self {
            contours: Vec::new(),
            used: 0,
            pos_side: Vec::new(),
            neg_side: Vec::new(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.used = 0;
    }

    pub(crate) fn contours(&self) -> &[PathContour] {
        &self.contours[..self.used]
    }

    // Builds only the two offset sides for a single open non-round-capped
    // contour, returning `Some((pos, neg))` when the polyline has segments so
    // `PathSlicer::slice_sides` can slice them without copying into a
    // closed contour. Falls back to `None` for degenerate dot contours.
    pub(crate) fn build_open_sides(
        &mut self,
        points: &[Point],
        stroke: Stroke,
    ) -> Option<(&[Point], &[Point])> {
        let half = stroke.half_width();
        if !is_finite_positive(half) {
            return None;
        }
        let (_, last_seg) = self.trace_sides(points, ContourClosure::Open, stroke, half)?;
        let end = cap_offset(last_seg.end, last_seg.tangent, 1.0, stroke.cap, half);
        self.pos_side.push(offset(end, last_seg.across));
        self.neg_side.push(end - last_seg.across);
        Some((&self.pos_side, &self.neg_side))
    }

    // Materializes the sides built by `build_open_sides` into a closed contour
    // when monotone side slicing rejects them (e.g. a sharp spike that turns
    // back in x).
    pub(crate) fn materialize_open_sides(&mut self) {
        let pos_len = self.pos_side.len();
        let neg_len = self.neg_side.len();
        let contour = next_contour_in(&mut self.contours, &mut self.used);
        contour.reserve(pos_len + neg_len);
        contour.extend_from_slice(&self.pos_side);
        contour.extend(self.neg_side.iter().copied().rev());
    }

    // Builds joined closed fill contours for an open or closed polyline using
    // exact stroke joins and caps so every opacity shares one stroke geometry
    // and `PathSlicer` slices polylines directly into GPU trapezoids.
    pub(crate) fn add_contour(
        &mut self,
        points: &[Point],
        closure: ContourClosure,
        stroke: Stroke,
    ) {
        let half = stroke.half_width();
        if !is_finite_positive(half) {
            return;
        }
        let is_closed = closure == ContourClosure::Closed;
        let Some((first_seg, last_seg)) = self.trace_sides(points, closure, stroke, half) else {
            if let Some(&first) = points.first()
                && first.x.is_finite()
                && first.y.is_finite()
                && points.iter().all(|pt| pt.x.is_finite() && pt.y.is_finite())
            {
                self.add_dot(first, stroke.cap, half);
            }
            return;
        };
        if is_closed {
            push_join(
                &mut self.pos_side,
                &mut self.neg_side,
                &last_seg,
                &first_seg,
                stroke.join,
                half,
            );
            let outer = next_contour_in(&mut self.contours, &mut self.used);
            outer.extend_from_slice(&self.pos_side);
            let inner = next_contour_in(&mut self.contours, &mut self.used);
            inner.extend(self.neg_side.iter().copied().rev());
        } else {
            self.finish_open_polyline(first_seg, last_seg, stroke.cap, half);
        }
    }

    fn trace_sides(
        &mut self,
        points: &[Point],
        closure: ContourClosure,
        stroke: Stroke,
        half: f32,
    ) -> Option<(Segment, Segment)> {
        let (&first, rest) = points.split_first()?;
        if !(first.x.is_finite() && first.y.is_finite()) {
            return None;
        }
        self.pos_side.clear();
        self.neg_side.clear();
        self.pos_side.reserve(points.len());
        self.neg_side.reserve(points.len());
        let closing = (closure == ContourClosure::Closed).then_some(&first);
        let mut ends: Option<(Segment, Segment)> = None;
        let mut start = first;
        for &end in rest.iter().chain(closing) {
            let Some(segment) = Segment::new(start, end, half) else {
                // A segment to a point that is not finite has no length either.
                if !(end.x.is_finite() && end.y.is_finite()) {
                    return None;
                }
                continue;
            };
            start = end;
            if let Some((_, last)) = &mut ends {
                push_join(
                    &mut self.pos_side,
                    &mut self.neg_side,
                    last,
                    &segment,
                    stroke.join,
                    half,
                );
                *last = segment;
            } else {
                if closing.is_none() {
                    let cap = cap_offset(segment.start, segment.tangent, -1.0, stroke.cap, half);
                    self.pos_side.push(offset(cap, segment.across));
                    self.neg_side.push(cap - segment.across);
                }
                ends = Some((segment, segment));
            }
        }
        ends
    }

    fn finish_open_polyline(
        &mut self,
        first_seg: Segment,
        last: Segment,
        cap: StrokeCap,
        half: f32,
    ) {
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

    // Paints a degenerate zero-length contour when the stroke cap has area.
    fn add_dot(&mut self, center: Point, cap: StrokeCap, half: f32) {
        match cap {
            StrokeCap::Butt => {}
            StrokeCap::Square => {
                next_contour_in(&mut self.contours, &mut self.used).extend([
                    Point::new(center.x - half, center.y + half),
                    Point::new(center.x + half, center.y + half),
                    Point::new(center.x + half, center.y - half),
                    Point::new(center.x - half, center.y - half),
                ]);
            }
            StrokeCap::Round => {
                let count = disc_points(half);
                let (sin, cos) = (TAU / count as f32).sin_cos();
                let (mut x, mut y) = (half, 0.0_f32);
                let points = next_contour_in(&mut self.contours, &mut self.used);
                for _ in 0..count {
                    points.push(Point::new(center.x + x, center.y + y));
                    (x, y) = (x * cos + y * sin, y * cos - x * sin);
                }
            }
        }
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
pub(crate) struct Segment {
    start: Point,
    pub(crate) end: Point,
    pub(crate) tangent: Point,
    pub(crate) across: Point,
    length: f32,
}

impl Segment {
    // `None` for a segment with no length or with a point that is not finite.
    #[inline]
    fn new(start: Point, end: Point, half: f32) -> Option<Self> {
        let segment = Self::between(start, end, half);
        is_finite_positive(segment.length).then_some(segment)
    }

    // A segment with no length has no number for its direction.
    #[inline]
    pub(crate) fn between(start: Point, end: Point, half: f32) -> Self {
        let delta = end - start;
        let length = delta.distance();
        let inv_length = 1.0 / length;
        let tangent = Point::new(delta.x * inv_length, delta.y * inv_length);
        let across = Point::new(-tangent.y * half, tangent.x * half);
        Self {
            start,
            end,
            tangent,
            across,
            length,
        }
    }
}

pub(crate) fn cap_offset(
    point: Point,
    tangent: Point,
    dir: f32,
    cap: StrokeCap,
    half: f32,
) -> Point {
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

// How a stroke turns from one segment to the next.
pub(crate) struct Turn {
    // The cross product of the two directions, and one more than their dot
    // product.
    cross: f32,
    denom: f32,
    // From the point between the segments to the corner of their edges.
    miter: Point,
    // Whether the inner corner lies on both segments, and the inner end of
    // each beside the other: past a shorter one, one corner cuts a wedge off.
    inner_fits: bool,
}

impl Turn {
    #[inline]
    pub(crate) fn between(prev: &Segment, next: &Segment, half: f32) -> Self {
        let dot = prev.tangent.x * next.tangent.x + prev.tangent.y * next.tangent.y;
        let cross = prev.tangent.x * next.tangent.y - prev.tangent.y * next.tangent.x;
        let denom = 1.0 + dot;
        let inv_denom = 1.0 / denom;
        Self {
            cross,
            denom,
            miter: Point::new(
                (prev.across.x + next.across.x) * inv_denom,
                (prev.across.y + next.across.y) * inv_denom,
            ),
            inner_fits: half * cross.abs() * at_least(inv_denom, 1.0)
                <= at_most(prev.length, next.length),
        }
    }

    // From the point between the two segments to the corner on its one side,
    // the opposite of that to the other, when each side takes one point: a
    // straight joint, or a miter within its limit whose inner corner lies on
    // both segments, as a curve's points make it.
    #[inline]
    pub(crate) fn single_corner(&self, next: &Segment, join: StrokeJoin) -> Option<Point> {
        if self.cross.abs() <= 1.0e-6 && self.denom > 1.0 {
            Some(next.across)
        } else {
            (join == StrokeJoin::Miter && self.denom >= MIN_MITER_DENOM && self.inner_fits)
                .then_some(self.miter)
        }
    }
}

// Joins `prev` to `next` on both sides.
#[inline]
fn push_join(
    pos_side: &mut Vec<Point>,
    neg_side: &mut Vec<Point>,
    prev: &Segment,
    next: &Segment,
    join: StrokeJoin,
    half: f32,
) {
    let pivot = next.start;
    let turn = Turn::between(prev, next, half);
    if let Some(across) = turn.single_corner(next, join) {
        pos_side.push(offset(pivot, across));
        neg_side.push(pivot - across);
        return;
    }
    let miter = (turn.denom > 1.0e-5).then_some(turn.miter);
    let inner_fits = turn.inner_fits && miter.is_some();
    push_corner(
        (pos_side, neg_side),
        (prev, next),
        (turn.cross, turn.denom),
        (miter, inner_fits),
        join,
        half,
    );
}

// Joins `prev` to `next`, whose cross and dot products give `cross` and
// `denom`, where a side takes more than one point.
fn push_corner(
    (pos_side, neg_side): (&mut Vec<Point>, &mut Vec<Point>),
    (prev, next): (&Segment, &Segment),
    (cross, denom): (f32, f32),
    (miter, inner_fits): (Option<Point>, bool),
    join: StrokeJoin,
    half: f32,
) {
    let pivot = next.start;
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
    // within both adjacent segments. Otherwise each segment ends at the point
    // between them: a straight way across the corner turns against the fill
    // and leaves a hole where one segment is the only one to cover it.
    if inner_fits && let Some(m) = outer_m {
        inner.push(pivot - m);
    } else {
        inner.extend([pivot - outer_a0, pivot, pivot - outer_a1]);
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
