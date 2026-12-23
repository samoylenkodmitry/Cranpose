// The seam where the wall's two ends do not meet: between whole numbers the
// wind leaves a cut from the middle to the left edge, mended with gold.

use std::rc::Rc;

use cranpose_ui::{
    composable, Brush, Canvas, Color, DrawScope, DrawStyle, Modifier, Path, Point, Size,
};

use super::{
    copies::Copies,
    painter::{noise, smooth},
    view::View,
};

#[composable(no_skip)]
pub(super) fn GoldSeam(size: Size, unit: f32, copies: Rc<Copies>, view: View) {
    Canvas(Modifier::empty().size(size), move |scope| {
        let wind = view.wind.get();
        let open = (wind - wind.round()).abs();
        if open <= 0.0 {
            return;
        }
        let points: Vec<Point> = copies.cut(wind).collect();
        let width = unit * 0.95 * smooth(0.0, 0.10, open);
        for layer in &LAYERS {
            seam_layer(scope, &points, width, layer);
        }
    });
}

// One pass of the seam: how far it lies off the cut, in its widths, how wide
// it is, and its colour.
struct Layer {
    aside: (f32, f32),
    width: f32,
    color: Color,
}

const LAYERS: [Layer; 5] = [
    Layer {
        aside: (0.30, 0.55),
        width: 1.35,
        color: Color(0.05, 0.05, 0.09, 0.30),
    },
    Layer {
        aside: (0.0, 0.0),
        width: 1.0,
        color: Color(0.47, 0.29, 0.07, 1.0),
    },
    Layer {
        aside: (-0.05, -0.07),
        width: 0.78,
        color: Color(0.83, 0.58, 0.20, 1.0),
    },
    Layer {
        aside: (-0.12, -0.16),
        width: 0.42,
        color: Color(0.97, 0.80, 0.42, 1.0),
    },
    Layer {
        aside: (-0.17, -0.22),
        width: 0.14,
        color: Color(1.0, 0.96, 0.80, 0.95),
    },
];

fn seam_layer(scope: &mut dyn DrawScope, points: &[Point], width: f32, layer: &Layer) {
    let last = points.len() - 1;
    let half = |index: usize| {
        let along = index as f32 / last as f32;
        // Thin in the middle of the picture, uneven as poured gold is.
        let pour = 1.0 + 0.34 * noise(along * 21.0, 0.0, 9) + 0.16 * noise(along * 58.0, 3.0, 12);
        0.5 * width * layer.width * (0.08 + 0.92 * along) * pour
    };
    let edge = |index: usize, side: f32| {
        let (before, after) = (
            points[index.saturating_sub(1)],
            points[(index + 1).min(last)],
        );
        let (dx, dy) = (after.x - before.x, after.y - before.y);
        let length = dx.hypot(dy).max(1.0e-3);
        let (at, out) = (points[index], side * half(index));
        Point::new(
            at.x - dy / length * out + layer.aside.0 * width,
            at.y + dx / length * out + layer.aside.1 * width,
        )
    };
    let mut path = Path::new();
    path.move_to(edge(0, 1.0));
    for index in 1..=last {
        path.line_to(edge(index, 1.0));
    }
    for index in (0..=last).rev() {
        path.line_to(edge(index, -1.0));
    }
    path.close();
    scope.draw_path(&path, Brush::solid(layer.color), DrawStyle::Fill);
}
