//! The draws a scope paints with a gradient, for the tests of each renderer:
//! a gradient lies in the coordinates of the scope that draws, whatever shape
//! shows it.

use std::f32::consts::TAU;

use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, DrawScope, DrawStyle, Path, Point, Rect, Size, Stroke, TileMode,
};

// The side of the picture.
pub(crate) const SIDE: u32 = 64;

// The size of the node, which fills the picture at a scale of 1.
pub(crate) const SIZE: Size = Size {
    width: SIDE as f32,
    height: SIDE as f32,
};

// Draws one shape inside the scope with a brush.
type Draw = fn(&mut dyn DrawScope, Brush);

// The grey level, from 0 to 1, of a gradient at a point of a scope.
type Level = fn(Point, Size) -> f32;

// Runs a draw in a scope inside the one it gets.
type Within = fn(&mut dyn DrawScope, &mut dyn FnMut(&mut dyn DrawScope));

// A scope that draws.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    name: &'static str,
    within: Within,
    // A point of the node's scope in its coordinates.
    point: fn(Point) -> Point,
    size: Size,
}

const AREA: Rect = Rect {
    x: 11.0,
    y: 9.0,
    width: 30.0,
    height: 22.0,
};
const CENTER: Point = Point { x: 27.0, y: 23.0 };

// The whole scope and every kind of shape inside it.
const DRAWS: [(&str, Draw); 12] = [
    ("scope", |scope, brush| scope.draw_rect(brush)),
    ("rect", |scope, brush| scope.draw_rect_at(AREA, brush)),
    ("round rect", |scope, brush| {
        scope.draw_round_rect_at(AREA, brush, CornerRadii::uniform(6.0));
    }),
    ("circle", |scope, brush| {
        scope.draw_circle(brush, CENTER, 13.0);
    }),
    ("stroked rect", |scope, brush| {
        scope.draw_rect_at_stroked(AREA, brush, Stroke::new(7.0));
    }),
    ("stroked round rect", |scope, brush| {
        scope.draw_round_rect_at_stroked(AREA, brush, CornerRadii::uniform(8.0), Stroke::new(7.0));
    }),
    ("stroked circle", |scope, brush| {
        scope.draw_circle_stroked(brush, CENTER, 13.0, Stroke::new(7.0));
    }),
    ("arc", |scope, brush| {
        scope.draw_arc(brush, CENTER, 14.0, 0.4, 2.6, Stroke::new(8.0));
    }),
    ("sector", |scope, brush| {
        scope.draw_annular_sector(brush, CENTER, 4.0, 17.0, 3.4, 2.1);
    }),
    ("lines", |scope, brush| {
        for (y, end) in [(12.0, 36.0), (24.0, 30.0)] {
            scope.draw_line(
                brush.clone(),
                Point::new(10.0, y),
                Point::new(end, y + 4.0),
                Stroke::new(7.0),
            );
        }
    }),
    ("path", |scope, brush| {
        scope.draw_path(&triangle(), brush, DrawStyle::Fill);
    }),
    ("stroked path", |scope, brush| {
        scope.draw_path(&triangle(), brush, DrawStyle::Stroke(Stroke::new(6.0)));
    }),
];

fn triangle() -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(12.0, 10.0));
    path.line_to(Point::new(40.0, 18.0));
    path.line_to(Point::new(18.0, 34.0));
    path.close();
    path
}

// The node's own scope, and one in each kind of step.
pub(crate) const PLACES: [Place; 5] = [
    Place {
        name: "in the node's scope",
        within: |scope, draw| draw(scope),
        point: |point| point,
        size: SIZE,
    },
    Place {
        name: "in an inset scope",
        within: |scope, draw| scope.inset(7.0, 5.0, 9.0, 11.0, draw),
        point: |point| Point::new(point.x - 7.0, point.y - 5.0),
        size: Size {
            width: SIDE as f32 - 16.0,
            height: SIDE as f32 - 16.0,
        },
    },
    Place {
        name: "in a moved scope",
        within: |scope, draw| scope.translate(6.0, 8.0, draw),
        point: |point| Point::new(point.x - 6.0, point.y - 8.0),
        size: SIZE,
    },
    Place {
        name: "in a scaled scope",
        within: |scope, draw| scope.scale(1.25, 1.25, Point::ZERO, draw),
        point: |point| Point::new(point.x / 1.25, point.y / 1.25),
        size: SIZE,
    },
    Place {
        name: "in a turned scope",
        within: |scope, draw| scope.rotate(30.0, Point::new(30.0, 26.0), draw),
        point: |point| {
            let (sin, cos) = 30.0_f32.to_radians().sin_cos();
            let (x, y) = (point.x - 30.0, point.y - 26.0);
            Point::new(30.0 + x * cos + y * sin, 26.0 + y * cos - x * sin)
        },
        size: SIZE,
    },
];

// The gradients, some of whose points name the far edge of the scope.
fn brushes() -> [(&'static str, Brush, Level); 9] {
    let ramp = || vec![Color::BLACK, Color::WHITE];
    [
        (
            "across the scope",
            Brush::horizontal_gradient(ramp(), 0.0, f32::INFINITY),
            |at, size| at.x / size.width,
        ),
        (
            "corner to corner",
            Brush::linear_gradient(ramp()),
            |at, size| {
                (at.x * size.width + at.y * size.height)
                    / (size.width * size.width + size.height * size.height)
            },
        ),
        (
            "between two points",
            Brush::vertical_gradient(ramp(), 8.0, 44.0),
            |at, _| (at.y - 8.0) / 36.0,
        ),
        (
            "that ends inside",
            Brush::vertical_gradient(ramp(), -2.0, 24.0),
            |at, _| (at.y + 2.0) / 26.0,
        ),
        (
            "through three colours",
            Brush::vertical_gradient_tiled(
                vec![Color::BLACK, Color::WHITE, Color::BLACK],
                0.0,
                40.0,
                TileMode::Repeated,
            ),
            |at, _| 1.0 - ((at.y / 40.0).rem_euclid(1.0) * 2.0 - 1.0).abs(),
        ),
        (
            "around a point",
            Brush::radial_gradient(ramp(), Point::new(20.0, 16.0), 40.0),
            |at, _| (at.x - 20.0).hypot(at.y - 16.0) / 40.0,
        ),
        (
            "around the scope's edge",
            Brush::radial_gradient(ramp(), Point::new(f32::INFINITY, 20.0), f32::INFINITY),
            |at, size| (at.x - size.width).hypot(at.y - 20.0) / (size.width.min(size.height) * 0.5),
        ),
        (
            "by the angle",
            Brush::sweep_gradient(ramp(), Point::new(26.0, 20.0)),
            |at, _| ((at.y - 20.0).atan2(at.x - 26.0) / TAU).rem_euclid(1.0),
        ),
        (
            "by the angle around the scope's edge",
            Brush::sweep_gradient(ramp(), Point::new(f32::INFINITY, 20.0)),
            |at, size| ((at.y - 20.0).atan2(at.x - size.width) / TAU).rem_euclid(1.0),
        ),
    ]
}

// A shape with its brush over an opaque black scope.
#[derive(Clone)]
pub(crate) struct Case {
    place: Place,
    draw: Draw,
    brush: Brush,
}

impl Case {
    // Records the shape where its scope lies in the node's.
    pub(crate) fn record(&self, scope: &mut dyn DrawScope) {
        scope.draw_rect(Brush::solid(Color::BLACK));
        (self.place.within)(scope, &mut |scope| (self.draw)(scope, self.brush.clone()));
    }
}

// Checks the shapes and gradients in each of `places` with `picture`, which
// gives the red level of each pixel of a [`SIDE`] by [`SIDE`] picture.
// `node_point` tells which point of the node a point of the picture shows.
pub(crate) fn check_all(
    places: &[Place],
    tolerance: f32,
    node_point: impl Fn(Point) -> Point,
    mut picture: impl FnMut(Case) -> Vec<u8>,
) {
    let mut faults = Vec::new();
    for &place in places {
        for (shape, draw) in DRAWS {
            // The pixels that the shape covers whole are white in a white one.
            let brush = Brush::solid(Color::WHITE);
            let mask = picture(Case { place, draw, brush });
            let covered: Vec<usize> = (0..mask.len())
                .filter(|&pixel| mask[pixel] == 255)
                .collect();
            assert!(
                covered.len() > 60,
                "{shape} {} covers {}",
                place.name,
                covered.len()
            );
            for (name, brush, level) in brushes() {
                let drawn = picture(Case { place, draw, brush });
                let moved = |pixel: usize, dx: f32, dy: f32| {
                    let side = SIDE as usize;
                    let (x, y) = ((pixel % side) as f32, (pixel / side) as f32);
                    let at = (place.point)(node_point(Point::new(x + 0.5 + dx, y + 0.5 + dy)));
                    level(at, place.size).clamp(0.0, 1.0) * 255.0
                };
                let expected = |pixel: usize| moved(pixel, 0.0, 0.0);
                let off = |pixel: usize| (f32::from(drawn[pixel]) - expected(pixel)).abs();
                // A renderer may draw a turned scope through a picture, which
                // blends neighbours: a pixel beside a seam or a bend tells
                // nothing about the place of the gradient.
                let even = |&pixel: &usize| {
                    [(1.0, 0.0), (0.0, 1.0)].iter().all(|&(dx, dy)| {
                        let around = moved(pixel, dx, dy) + moved(pixel, -dx, -dy);
                        (around * 0.5 - expected(pixel)).abs() < 1.0
                    })
                };
                let compared: Vec<usize> = covered.iter().copied().filter(even).collect();
                assert!(
                    compared.len() > 30,
                    "{shape} {}, a gradient {name}: {} pixels tell its place",
                    place.name,
                    compared.len()
                );
                let worst = compared
                    .iter()
                    .copied()
                    .max_by(|&a, &b| off(a).total_cmp(&off(b)));
                if let Some(pixel) = worst.filter(|&pixel| off(pixel) > tolerance) {
                    let side = SIDE as usize;
                    faults.push(format!(
                        "{shape} {}, a gradient {name}: pixel ({}, {}) is {}, not {}",
                        place.name,
                        pixel % side,
                        pixel / side,
                        drawn[pixel],
                        expected(pixel)
                    ));
                }
            }
        }
    }
    assert!(
        faults.is_empty(),
        "{} faults:\n{}",
        faults.len(),
        faults.join("\n")
    );
}
