// The brass lamp on the frame, which lights the picture at night.

use cranpose_ui::{
    composable, Box, BoxSpec, Brush, Color, CornerRadii, LayerShape, Modifier, Point, Rect,
    RoundedCornerShape, Size,
};

use super::plan::WallPlan;

// Brass from its lit upper edge to its dark lower one.
pub(super) fn brass(height: f32) -> Brush {
    Brush::vertical_gradient_stops(
        vec![
            (0.0, Color(0.66, 0.44, 0.14, 1.0)),
            (0.22, Color(1.0, 0.88, 0.54, 1.0)),
            (0.45, Color(0.88, 0.64, 0.25, 1.0)),
            (0.80, Color(0.62, 0.40, 0.12, 1.0)),
            (1.0, Color(0.40, 0.24, 0.07, 1.0)),
        ],
        0.0,
        height,
        cranpose_ui::TileMode::Clamp,
    )
}

#[composable(no_skip)]
pub(super) fn PictureLamp(plan: WallPlan) {
    let lamp = plan.lamp;
    let u = plan.u;
    Box(
        Modifier::empty()
            .absolute_offset(lamp.x, lamp.y)
            .size(Size::new(lamp.width, lamp.height))
            .drop_shadow(
                LayerShape::Rounded(RoundedCornerShape::uniform(0.5 * lamp.height)),
                move |shadow| {
                    shadow.radius = 0.8 * u;
                    shadow.offset = Point::new(0.5 * u, 0.9 * u);
                    shadow.color = Color(0.05, 0.05, 0.08, 1.0);
                    shadow.alpha = 0.5;
                },
            )
            .draw_behind(move |scope| {
                let size = scope.size();
                let (width, height) = (size.width, size.height);
                // The arms that hold it to the frame.
                for x in [0.24, 0.76] {
                    scope.draw_round_rect_at(
                        Rect {
                            x: width * x - 0.4 * u,
                            y: height * 0.5,
                            width: 0.8 * u,
                            height: height * 0.5 + 0.9 * u,
                        },
                        brass(height * 0.5 + 0.9 * u),
                        CornerRadii::uniform(0.2 * u),
                    );
                }
                scope.draw_round_rect(brass(height), CornerRadii::uniform(0.5 * height));
                for x in [0.0, width - 1.3 * u] {
                    scope.draw_round_rect_at(
                        Rect {
                            x,
                            y: -0.08 * u,
                            width: 1.3 * u,
                            height: height + 0.16 * u,
                        },
                        brass(height + 0.16 * u),
                        CornerRadii::uniform(0.4 * u),
                    );
                }
            }),
        BoxSpec::default(),
        || {},
    );
}
