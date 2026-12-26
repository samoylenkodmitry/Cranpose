// The walk that cuts a polyline into the dashes of a pattern.

use crate::{DashPathEffect, Point, Rect};

// More dashes than this along one polyline tell nothing apart on a screen, so
// the pattern gives way to the plain line. Skia stops at a million.
const MAX_DASHES: f32 = 100_000.0;

// Hands `dash` each dash of the polyline through `points`, as
// `DashPathEffect::for_each_dash` does. Of a polyline with more dashes than
// `MAX_DASHES`, those inside `near` alone count.
pub(crate) fn walk_dashes(
    pattern: &DashPathEffect,
    points: &[Point],
    near: Option<Rect>,
    mut dash: impl FnMut(&[Point]),
) {
    let Some(period) = pattern.period() else {
        dash(points);
        return;
    };
    let lines = || points.windows(2).map(|pair| (pair[0], pair[1]));
    let few = |length: f32| length * (pattern.intervals().len() / 2) as f32 / period <= MAX_DASHES;
    let near = if few(lines().map(|(start, end)| (end - start).distance()).sum()) {
        None
    } else if let Some(near) = near
        && few(lines()
            .map(|(start, end)| Stretch::of(start, end, near).length)
            .sum())
    {
        Some(near)
    } else {
        dash(points);
        return;
    };
    let mut walk = DashWalk {
        pattern,
        period,
        index: 0,
        into: 0.0,
        current: Vec::new(),
        dash,
    };
    walk.enter(pattern.phase());
    for (start, end) in lines() {
        let Some(near) = near else {
            walk.along(start, end);
            continue;
        };
        let stretch = Stretch::of(start, end, near);
        walk.pass(stretch.before);
        walk.along(stretch.start, stretch.end);
        walk.pass(stretch.after);
    }
    walk.end_dash();
}

// The part of a line inside a rect, with the lengths before and after it. A line
// outside the rect has its end alone there.
struct Stretch {
    before: f32,
    start: Point,
    end: Point,
    length: f32,
    after: f32,
}

impl Stretch {
    // In double precision: a share of a far line in `f32` is off by more than
    // a screen.
    fn of(start: Point, end: Point, near: Rect) -> Self {
        let axes = [
            (start.x, end.x, near.x, near.width),
            (start.y, end.y, near.y, near.height),
        ]
        .map(|(start, end, low, size)| {
            let start = f64::from(start);
            let edges = [f64::from(low), f64::from(low) + f64::from(size)];
            (start, f64::from(end) - start, edges)
        });
        let (mut from, mut to) = (0.0_f64, 1.0_f64);
        for (start, delta, edges) in axes {
            let [low, high] = edges.map(|edge| (edge - start) / delta);
            from = from.max(low.min(high));
            to = to.min(low.max(high));
        }
        if from >= to {
            (from, to) = (1.0, 1.0);
        }
        let at = |share: f64| {
            let [x, y] = axes.map(|(start, delta, _)| narrow(start + delta * share));
            Point::new(x, y)
        };
        let squares = axes.map(|(_, delta, _)| delta * delta);
        let length = (squares[0] + squares[1]).sqrt();
        Self {
            before: narrow(from * length),
            start: at(from),
            end: at(to),
            length: narrow((to - from) * length),
            after: narrow((1.0 - to) * length),
        }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "a coordinate or a length needs no more than `f32` once it is worked out"
)]
fn narrow(value: f64) -> f32 {
    value as f32
}

struct DashWalk<'a, F> {
    pattern: &'a DashPathEffect,
    period: f32,
    // Which interval of the pattern the walk is in, and how far.
    index: usize,
    into: f32,
    current: Vec<Point>,
    dash: F,
}

impl<F: FnMut(&[Point])> DashWalk<'_, F> {
    fn interval(&self) -> f32 {
        self.pattern.intervals()[self.index].max(0.0)
    }

    // Goes on `offset` into the pattern.
    fn enter(&mut self, offset: f32) {
        self.index = 0;
        self.into = offset.rem_euclid(self.period);
        // A dash with no length starts the pattern as a dot, so it is not passed.
        while self.into >= self.interval().max(f32::MIN_POSITIVE) {
            self.into -= self.interval();
            self.next_interval();
        }
    }

    fn next_interval(&mut self) {
        self.index = (self.index + 1) % self.pattern.intervals().len();
    }

    fn along(&mut self, start: Point, end: Point) {
        let delta = end - start;
        let length = delta.distance();
        let at = |distance: f32| {
            let t = if length > 0.0 { distance / length } else { 0.0 };
            Point::new(start.x + delta.x * t, start.y + delta.y * t)
        };
        let mut walked = 0.0;
        while walked < length {
            let step = (self.interval() - self.into).min(length - walked);
            if self.index.is_multiple_of(2) {
                if self.current.is_empty() {
                    self.current.push(at(walked));
                }
                self.current.push(at(walked + step));
            }
            walked += step;
            self.into += step;
            if self.into >= self.interval() {
                self.end_dash();
                self.into = 0.0;
                self.next_interval();
            }
        }
    }

    // Goes `distance` on without a dash.
    fn pass(&mut self, distance: f32) {
        if distance > 0.0 {
            self.end_dash();
            let before: f32 = self.pattern.intervals()[..self.index]
                .iter()
                .map(|interval| interval.max(0.0))
                .sum();
            self.enter(before + self.into + distance);
        }
    }

    fn end_dash(&mut self) {
        if self.current.len() >= 2 {
            (self.dash)(&self.current);
        }
        self.current.clear();
    }
}
