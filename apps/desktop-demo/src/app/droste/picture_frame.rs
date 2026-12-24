// The frame around the picture of the wall.

use cranpose_ui::{composable, Box, BoxSpec, Color, LayerShape, Modifier, Point, Rect, Size};

use super::{
    gallery::{Gallery, Painting},
    moulding::Side,
    plan::WallPlan,
    tile::paint,
};

#[composable(no_skip)]
pub(super) fn PictureFrame(plan: WallPlan, gallery: Gallery) {
    let frame = plan.frame();
    let u = plan.u;
    Box(
        Modifier::empty()
            .absolute_offset(frame.x, frame.y)
            .size(Size::new(frame.width, frame.height))
            // The frame stands off the wall: a soft shadow far from it and a
            // dark one close by.
            .drop_shadow(LayerShape::Rectangle, move |shadow| {
                shadow.radius = 2.6 * u;
                shadow.offset = Point::new(1.3 * u, 1.9 * u);
                shadow.color = Color(0.05, 0.05, 0.10, 1.0);
                shadow.alpha = 0.55;
            })
            .drop_shadow(LayerShape::Rectangle, move |shadow| {
                shadow.radius = 0.7 * u;
                shadow.offset = Point::new(0.35 * u, 0.5 * u);
                shadow.color = Color(0.03, 0.03, 0.06, 1.0);
                shadow.alpha = 0.7;
            })
            .draw_behind(move |scope| {
                let (width, height) = (scope.size().width, scope.size().height);
                let band = plan.band;
                let bar = |x: f32, y: f32, width: f32, height: f32| Rect {
                    x,
                    y,
                    width,
                    height,
                };
                for (side, rect) in [
                    (Side::Top, bar(0.0, 0.0, width, band)),
                    (Side::Bottom, bar(0.0, height - band, width, band)),
                    (Side::Left, bar(0.0, 0.0, band, height)),
                    (Side::Right, bar(width - band, 0.0, band, height)),
                ] {
                    paint(scope, &gallery, Painting::Moulding(side), rect, 1.0);
                }
            }),
        BoxSpec::default(),
        || {},
    );
}
