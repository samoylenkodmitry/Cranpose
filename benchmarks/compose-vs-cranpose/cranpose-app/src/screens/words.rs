use std::rc::Rc;

use cranpose::prelude::*;
use cranpose_ui::widgets::{FlowRow, FlowSpec};

use super::text_style;

const INK: Color = Color::from_rgb_u8(0x11, 0x18, 0x27);
const SPOKEN: Color = Color::from_rgb_u8(0x0E, 0xA5, 0xE9);
const JUMP: usize = 37;

/// The words of a song, each a `Text` of its own in one `FlowRow`. The word
/// that is sung takes another colour, and each frame sings another one: two
/// words of them all change.
#[composable]
pub fn WordsScreen(words: usize) {
    let sung: Rc<[MutableState<bool>]> =
        remember(|| (0..words.max(2)).map(|_| mutableStateOf(false)).collect()).with(Rc::clone);
    let singing = Rc::clone(&sung);
    LaunchedEffect((), async move |scope| {
        let clock = scope.runtime().frame_clock();
        let mut at = 0;
        loop {
            clock.next_frame().await;
            singing[at].set(false);
            at = (at + JUMP) % singing.len();
            singing[at].set(true);
        }
    });
    FlowRow(
        Modifier::empty().fill_max_width().weight(1.0).padding(6.0),
        FlowSpec::default()
            .main_axis_spacing(4.0)
            .cross_axis_spacing(1.0),
        move || {
            for (index, sung) in sung.iter().enumerate() {
                Word(index, *sung);
            }
        },
    );
}

#[composable]
fn Word(index: usize, sung: MutableState<bool>) {
    let color = if sung.get() { SPOKEN } else { INK };
    Text(
        format!("{index:04}"),
        Modifier::empty(),
        text_style(8.5, color, false),
    );
}
