use std::fmt::Write;

use cranpose::prelude::*;

const INK: Color = Color::from_rgb_u8(0x11, 0x18, 0x27);
const PALE: Color = Color::from_rgb_u8(0x9C, 0xA3, 0xAF);

/// `columns × rows` numbers on one canvas, no number twice on a screen or in
/// the frame before, dark large and pale small ones by turns: a renderer meets
/// each text for the first time in each frame.
#[composable]
pub fn CountersScreen(columns: usize, rows: usize) {
    let frame = rememberMutableStateOf(|| 0usize);
    LaunchedEffect((), async move |scope| {
        let clock = scope.runtime().frame_clock();
        let mut index = 0;
        loop {
            clock.next_frame().await;
            index += 1;
            frame.set(index);
        }
    });
    Canvas(
        Modifier::empty().fill_max_width().weight(1.0),
        move |scope| {
            // Read in the draw phase only: frames redraw, nothing recomposes.
            let first = frame.get() * columns * rows;
            let size = scope.size();
            let cell = Size::new(size.width / columns as f32, size.height / rows as f32);
            let large = DrawTextStyle::new(cell.height * 0.7);
            let small = DrawTextStyle::new(cell.height * 0.5);
            let mut number = String::new();
            for index in 0..columns * rows {
                let (row, column) = (index / columns, index % columns);
                let (style, color) = match (row + column) % 2 {
                    0 => (&large, INK),
                    _ => (&small, PALE),
                };
                number.clear();
                write!(number, "{}", 1000 + first + index).expect("a string takes any number");
                let corner = Point::new(column as f32 * cell.width, row as f32 * cell.height);
                scope.draw_text_from(corner, Brush::solid(color), &number, style);
            }
        },
    );
}
