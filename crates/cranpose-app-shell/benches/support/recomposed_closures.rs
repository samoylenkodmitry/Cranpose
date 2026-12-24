// Boxes with draw closures whose parent recomposes every frame.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui::{Box, BoxSpec, Brush, Color, Modifier, Rect};

const PAIRS: usize = 128;
const SIDE: f32 = 4.0;

// What the closures of a frame capture.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Captures {
    // The values of the frame before.
    Equal,
    // Another value at each frame.
    Changed,
}

#[composable]
fn Tile(modifier: Modifier) {
    Box(modifier.size_points(SIDE, SIDE), BoxSpec::default(), || {});
}

#[composable]
pub(crate) fn ClosuresRoot(handle: Rc<Cell<Option<MutableState<usize>>>>, captures: Captures) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    let shade = match captures {
        Captures::Equal => std::hint::black_box(step.get()) as f32 * 0.0,
        Captures::Changed => (step.get() % 100) as f32 / 100.0,
    };
    for index in 0..PAIRS {
        let level = index as f32 / PAIRS as f32;
        let color = Color(level, 1.0 - level, shade, 1.0);
        Tile(Modifier::empty().draw_behind(move |scope| scope.draw_rect(Brush::solid(color))));
        Tile(Modifier::empty().draw_with_content(move |scope| {
            scope.draw_content();
            let mark = Rect {
                x: 1.0,
                y: 1.0,
                width: level,
                height: 1.0,
            };
            scope.draw_rect_at(mark, Brush::solid(color));
        }));
    }
}
