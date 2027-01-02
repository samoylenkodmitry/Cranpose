use std::rc::Rc;

use cranpose::prelude::*;
use cranpose_ui::{
    text::Shadow,
    widgets::{FlowRow, FlowSpec},
};

use super::text_style;

const INK: Color = Color::from_rgb_u8(0x11, 0x18, 0x27);
const SPOKEN: Color = Color::from_rgb_u8(0x0E, 0xA5, 0xE9);
const JUMP: usize = 37;

#[derive(Clone, Copy, PartialEq)]
pub struct WordsLoad {
    pub words: usize,
    /// Whether a blurred shadow lies behind the sung word.
    pub glow: bool,
}

/// The words of a song, each a `Text` of its own in one `FlowRow`. The word
/// that is sung takes another colour, and each frame sings another one: two
/// words of them all change.
#[composable]
pub fn WordsScreen(load: WordsLoad) {
    let sung: Rc<[MutableState<bool>]> = remember(|| {
        (0..load.words.max(2))
            .map(|_| mutableStateOf(false))
            .collect()
    })
    .with(Rc::clone);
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
                Word(index, *sung, load.glow);
            }
        },
    );
}

#[composable]
fn Word(index: usize, sung: MutableState<bool>, glow: bool) {
    let sung = sung.get();
    let mut style = text_style(8.5, if sung { SPOKEN } else { INK }, false);
    if sung && glow {
        style.span_style.shadow = Some(Shadow {
            color: SPOKEN,
            offset: Point::default(),
            blur_radius: 4.0,
        });
    }
    Text(format!("{index:04}"), Modifier::empty(), style);
}
