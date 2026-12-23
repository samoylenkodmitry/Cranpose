// The lines a brush follows: straight runs, bends and free curves, kept as
// the short straight steps the brush takes along them.

use std::f32::consts::TAU;

use cranpose_ui::Point;

// How many steps a bend takes.
const BEND_STEPS: usize = 10;
// How many steps a free curve takes between two of its points.
const CURVE_STEPS: usize = 7;

#[derive(Clone, Debug, Default)]
pub(super) struct Trace {
    points: Vec<Point>,
}

// A trace that starts at (`x`, `y`).
pub(super) fn from(x: f32, y: f32) -> Trace {
    Trace {
        points: vec![Point::new(x, y)],
    }
}

// A trace of straight runs through `points`.
pub(super) fn straight(points: &[(f32, f32)]) -> Trace {
    Trace {
        points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
    }
}

// A free curve through `points`.
pub(super) fn curve(points: &[(f32, f32)]) -> Trace {
    let at = |index: usize| {
        let (x, y) = points[index.min(points.len() - 1)];
        Point::new(x, y)
    };
    let mut trace = Trace {
        points: Vec::with_capacity(points.len() * CURVE_STEPS + 1),
    };
    trace.points.push(at(0));
    for index in 0..points.len() - 1 {
        let before = at(index.saturating_sub(1));
        trace.curved([before, at(index), at(index + 1), at(index + 2)]);
    }
    trace
}

// A free curve through `points` that comes back to its start.
pub(super) fn closed(points: &[(f32, f32)]) -> Trace {
    let count = points.len();
    let at = |index: usize| {
        let (x, y) = points[index % count];
        Point::new(x, y)
    };
    let mut trace = Trace {
        points: Vec::with_capacity(count * CURVE_STEPS + 1),
    };
    trace.points.push(at(0));
    for index in 0..count {
        trace.curved([
            at(index + count - 1),
            at(index),
            at(index + 1),
            at(index + 2),
        ]);
    }
    trace
}

// A circle around (`x`, `y`).
pub(super) fn round(x: f32, y: f32, radius: f32) -> Trace {
    const STEPS: u8 = 24;
    Trace {
        points: (0..=STEPS)
            .map(|step| {
                let (sin, cos) = (f32::from(step) / f32::from(STEPS) * TAU).sin_cos();
                Point::new(x + radius * cos, y + radius * sin)
            })
            .collect(),
    }
}

impl Trace {
    pub(super) fn points(&self) -> &[Point] {
        &self.points
    }

    fn end(&self) -> Point {
        self.points[self.points.len() - 1]
    }

    pub(super) fn line(mut self, x: f32, y: f32) -> Self {
        self.points.push(Point::new(x, y));
        self
    }

    // Bends to (`x`, `y`), pulled toward (`by_x`, `by_y`).
    pub(super) fn bend(mut self, by_x: f32, by_y: f32, x: f32, y: f32) -> Self {
        let start = self.end();
        self.points.extend((1..=BEND_STEPS).map(|step| {
            let t = step as f32 / BEND_STEPS as f32;
            let (a, b, c) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t);
            Point::new(
                a * start.x + b * by_x + c * x,
                a * start.y + b * by_y + c * y,
            )
        }));
        self
    }

    // Comes back to the start in a straight run.
    pub(super) fn shut(mut self) -> Self {
        let start = self.points[0];
        self.points.push(start);
        self
    }

    // The trace turned by `degrees` about the origin and moved to (`x`, `y`).
    pub(super) fn placed(mut self, x: f32, y: f32, degrees: f32, scale: f32) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        for point in &mut self.points {
            let (px, py) = (point.x * scale, point.y * scale);
            *point = Point::new(x + px * cos - py * sin, y + px * sin + py * cos);
        }
        self
    }

    // The steps of a curve from the second of `knots` to the third.
    fn curved(&mut self, knots: [Point; 4]) {
        let [a, b, c, d] = knots;
        let along = |a: f32, b: f32, c: f32, d: f32, t: f32| {
            0.5 * (2.0 * b
                + (c - a) * t
                + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t
                + (3.0 * b - a - 3.0 * c + d) * t * t * t)
        };
        self.points.extend((1..=CURVE_STEPS).map(|step| {
            let t = step as f32 / CURVE_STEPS as f32;
            Point::new(along(a.x, b.x, c.x, d.x, t), along(a.y, b.y, c.y, d.y, t))
        }));
    }
}
