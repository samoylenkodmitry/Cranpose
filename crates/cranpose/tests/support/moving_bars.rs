// A screen of progress bars with round ends that all move in every frame. The
// picture changes in a strip at the end of each bar. The round ends of the
// bar's track lie beside that strip. A renderer that works them out for each
// strip shows the cost here. The framebuffer bench shows the screen with
// `SCREEN=moving_bars`.

use cranpose::prelude::*;

use super::frame_time::{Time, frame_time};

const BARS: usize = 24;
const PITCH: f32 = 20.0;
const THICK: f32 = 16.0;
const PERIOD_MS: u64 = 1_500;

const BACKGROUND: Color = Color::from_rgb_u8(15, 18, 32);
const TRACK: Color = Color::from_rgb_u8(40, 44, 64);
const FILL: Color = Color::from_rgb_u8(98, 160, 255);

// The share of its track that the bar `index` fills.
fn progress(index: usize, time: u64) -> f32 {
    let shifted = time + index as u64 * PERIOD_MS / BARS as u64;
    let at = (shifted % PERIOD_MS) as f32 / PERIOD_MS as f32;
    0.2 + 0.6 * (1.0 - (at * 2.0 - 1.0).abs())
}

#[composable]
fn Bar(index: usize, time: Time) {
    Box(
        Modifier::empty()
            .fill_max_width()
            .height(THICK)
            .background(TRACK)
            .rounded_corners(THICK / 2.0)
            .draw_behind(move |scope| {
                let size = scope.size();
                scope.draw_round_rect_at(
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: size.width * progress(index, time.get()),
                        height: size.height,
                    },
                    Brush::solid(FILL),
                    CornerRadii::uniform(THICK / 2.0),
                );
            }),
        BoxSpec::default(),
        || {},
    );
}

#[composable]
pub fn MovingBars() {
    let time = frame_time(|_| {});
    Column(
        Modifier::empty()
            .fill_max_size()
            .background(BACKGROUND)
            .padding_symmetric(10.0, 0.0),
        ColumnSpec::default().vertical_arrangement(LinearArrangement::SpacedBy(PITCH - THICK)),
        move || {
            for index in 0..BARS {
                cranpose_core::with_key(&index, || Bar(index, time));
            }
        },
    );
}
