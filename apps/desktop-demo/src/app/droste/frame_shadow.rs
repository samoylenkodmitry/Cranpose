// The shadow the frame throws on the picture in it. Every copy of the wall
// is the picture in a frame, so it lies along the edges of the wall.

use cranpose_ui::{composable, Brush, Canvas, Color, Modifier, Rect};

use super::plan::WallPlan;

#[composable(no_skip)]
pub(super) fn FrameShadow(plan: WallPlan) {
    let (wall, u) = (plan.size, plan.u);
    let shade = move |alpha: f32| Color(0.04, 0.04, 0.09, alpha);
    let bar = |x: f32, y: f32, width: f32, height: f32| Rect {
        x,
        y,
        width,
        height,
    };
    Canvas(Modifier::empty().size(wall), move |scope| {
        for (reach, dark) in [(5.2 * u, 0.34), (1.5 * u, 0.55)] {
            let colors = |from: f32, to: f32| vec![shade(from), shade(to)];
            scope.draw_rect_at(
                bar(0.0, 0.0, wall.width, reach),
                Brush::vertical_gradient(colors(dark, 0.0), 0.0, reach),
            );
            scope.draw_rect_at(
                bar(0.0, 0.0, reach, wall.height),
                Brush::horizontal_gradient(colors(dark, 0.0), 0.0, reach),
            );
            let thin = 0.35 * reach;
            let (bottom, right) = (wall.height - thin, wall.width - thin);
            scope.draw_rect_at(
                bar(0.0, bottom, wall.width, thin),
                Brush::vertical_gradient(colors(0.0, dark), bottom, wall.height),
            );
            scope.draw_rect_at(
                bar(right, 0.0, thin, wall.height),
                Brush::horizontal_gradient(colors(0.0, dark), right, wall.width),
            );
        }
    });
}
