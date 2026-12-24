// A screen that shows a piece of the edge of four discs, each far wider than
// the screen and past another corner of it. The edges move every frame. A
// renderer that walks an arc from its end to the screen shows the walk here.
// The framebuffer bench shows the screen with `SCREEN=disc_edges`.

use std::f32::consts::FRAC_1_SQRT_2;

use cranpose::prelude::*;

use super::frame_time::frame_time;

const RADIUS: f32 = 40_000.0;
// How far from the middle of the screen the edges lie.
const NEAREST: f32 = 90.0;
const FARTHEST: f32 = 170.0;
const PERIOD_MS: u64 = 1_800;

const BACKGROUND: Color = Color::from_rgb_u8(15, 18, 32);
const FILL: Color = Color::from_rgb_u8(67, 97, 238);

// The way from the middle of the screen to the centre of each disc.
const SIDES: [(f32, f32); 4] = [
    (-FRAC_1_SQRT_2, -FRAC_1_SQRT_2),
    (FRAC_1_SQRT_2, -FRAC_1_SQRT_2),
    (-FRAC_1_SQRT_2, FRAC_1_SQRT_2),
    (FRAC_1_SQRT_2, FRAC_1_SQRT_2),
];

#[composable]
pub fn DiscEdges() {
    let time = frame_time(|_| {});
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(BACKGROUND)
            .draw_behind(move |scope| {
                let size = scope.size();
                let at = (time.get() % PERIOD_MS) as f32 / PERIOD_MS as f32;
                let near = 1.0 - (at * 2.0 - 1.0).abs();
                let away = RADIUS + FARTHEST + (NEAREST - FARTHEST) * near;
                for (across, down) in SIDES {
                    let rect = Rect {
                        x: size.width / 2.0 + across * away - RADIUS,
                        y: size.height / 2.0 + down * away - RADIUS,
                        width: 2.0 * RADIUS,
                        height: 2.0 * RADIUS,
                    };
                    scope.draw_round_rect_at(
                        rect,
                        Brush::solid(FILL),
                        CornerRadii::uniform(RADIUS),
                    );
                }
            }),
        BoxSpec::default(),
        || {},
    );
}
