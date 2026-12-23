// The brass plate under the frame. The number on it is that of its copy, so
// `Numerals` puts it there.

use cranpose_ui::{
    composable, Box, BoxSpec, Brush, Color, CornerRadii, DrawScope, LayerShape, Modifier, Point,
    Rect, RoundedCornerShape, Size, Stroke, Text,
};

use super::{
    lettering::{lettering, CUT},
    plan::WallPlan,
};

#[composable(no_skip)]
pub(super) fn BrassPlate(plan: WallPlan) {
    let (plate, u) = (plan.plate, plan.u);
    Box(
        Modifier::empty()
            .absolute_offset(plate.x, plate.y)
            .size(Size::new(plate.width, plate.height))
            .drop_shadow(
                LayerShape::Rounded(RoundedCornerShape::uniform(0.25 * u)),
                move |shadow| {
                    shadow.radius = 0.6 * u;
                    shadow.offset = Point::new(0.3 * u, 0.45 * u);
                    shadow.color = Color(0.05, 0.05, 0.08, 1.0);
                    shadow.alpha = 0.6;
                },
            )
            .draw_behind(move |scope| plate_face(scope, u)),
        BoxSpec::default(),
        move || {
            let style = lettering(2.05 * u, CUT);
            Text(
                "Nº",
                Modifier::empty().absolute_offset(4.1 * u, 0.45 * u),
                style,
            );
        },
    );
}

fn plate_face(scope: &mut dyn DrawScope, u: f32) {
    let size = scope.size();
    let radii = CornerRadii::uniform(0.25 * u);
    scope.draw_round_rect(
        Brush::linear_gradient_stops(
            vec![
                (0.0, Color(0.98, 0.84, 0.50, 1.0)),
                (0.28, Color(0.86, 0.63, 0.26, 1.0)),
                (0.46, Color(0.98, 0.82, 0.46, 1.0)),
                (0.70, Color(0.80, 0.56, 0.20, 1.0)),
                (1.0, Color(0.66, 0.43, 0.13, 1.0)),
            ],
            Point::new(0.0, 0.0),
            Point::new(size.width, size.height),
            cranpose_ui::TileMode::Clamp,
        ),
        radii,
    );
    let line = |scope: &mut dyn DrawScope, inset: f32, color: Color, width: f32| {
        scope.draw_round_rect_at_stroked(
            Rect {
                x: inset,
                y: inset,
                width: size.width - 2.0 * inset,
                height: size.height - 2.0 * inset,
            },
            Brush::solid(color),
            CornerRadii::uniform(0.2 * u),
            Stroke::new(width),
        );
    };
    line(scope, 0.06 * u, Color(1.0, 0.93, 0.70, 0.75), 0.10 * u);
    line(scope, 0.36 * u, Color(0.35, 0.21, 0.05, 0.55), 0.07 * u);
    line(scope, 0.42 * u, Color(1.0, 0.92, 0.66, 0.45), 0.05 * u);
    for x in [1.15 * u, size.width - 1.15 * u] {
        let middle = Point::new(x, 0.5 * size.height);
        scope.draw_circle(
            Brush::solid(Color(0.30, 0.17, 0.04, 0.8)),
            Point::new(middle.x + 0.05 * u, middle.y + 0.07 * u),
            0.40 * u,
        );
        scope.draw_circle(
            Brush::radial_gradient(
                vec![
                    Color(1.0, 0.92, 0.64, 1.0),
                    Color(0.78, 0.55, 0.20, 1.0),
                    Color(0.52, 0.33, 0.10, 1.0),
                ],
                Point::new(middle.x - 0.12 * u, middle.y - 0.12 * u),
                0.46 * u,
            ),
            middle,
            0.36 * u,
        );
        scope.draw_line(
            Brush::solid(Color(0.24, 0.13, 0.03, 0.9)),
            Point::new(middle.x - 0.22 * u, middle.y + 0.14 * u),
            Point::new(middle.x + 0.22 * u, middle.y - 0.14 * u),
            Stroke::new(0.09 * u),
        );
    }
}
