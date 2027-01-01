// A screen of 240 small fills without round corners, whose heights change
// every frame: opaque and translucent solids and gradients that run down and
// across. Most of such a fill's cost is the work before its first pixel. The
// fills lie apart, so the screen also shows how a renderer's work grows with
// the number of places that change. The framebuffer bench shows the screen
// with `SCREEN=plain_fills`.

use cranpose::prelude::*;

use super::frame_time::frame_time;

const COLUMNS: usize = 20;
const ROWS: usize = 12;
const CELL: Size = Size::new(16.0, 40.0);
const WIDTH: f32 = 11.5;
const LEAST_HEIGHT: f32 = 4.0;
// The time in which a bar grows to its cell's height and shrinks again, and
// how far each bar is ahead of the one before.
const PERIOD_MS: usize = 1_400;
const STEP_MS: usize = 91;

const BACKGROUND: Color = Color::from_rgb_u8(15, 18, 32);
const FIRST: Color = Color::from_rgb_u8(247, 37, 133);
const LAST: Color = Color::from_rgb_u8(67, 97, 238);

fn brush(bar: usize, size: Size) -> Brush {
    let colors = || vec![FIRST, LAST];
    match bar % 4 {
        0 => Brush::solid(FIRST),
        1 => Brush::solid(LAST.with_alpha(0.5)),
        2 => Brush::vertical_gradient(colors(), 0.0, size.height),
        _ => Brush::horizontal_gradient(colors(), 0.0, size.width),
    }
}

#[composable]
pub fn PlainFills() {
    let time = frame_time(|_| {});
    Box(
        Modifier::empty()
            .fill_max_size()
            .background(BACKGROUND)
            .draw_behind(move |scope| {
                let now = time.get() as usize;
                for bar in 0..ROWS * COLUMNS {
                    let at = (now + STEP_MS * bar) % PERIOD_MS;
                    let grown = 1.0 - (at as f32 / PERIOD_MS as f32 * 2.0 - 1.0).abs();
                    let size =
                        Size::new(WIDTH, LEAST_HEIGHT + grown * (CELL.height - LEAST_HEIGHT));
                    let rect = Rect {
                        x: (bar % COLUMNS) as f32 * CELL.width,
                        y: (bar / COLUMNS + 1) as f32 * CELL.height - size.height,
                        width: size.width,
                        height: size.height,
                    };
                    scope.draw_rect_at(rect, brush(bar, size).over(rect));
                }
            }),
        BoxSpec::default(),
        || {},
    );
}
