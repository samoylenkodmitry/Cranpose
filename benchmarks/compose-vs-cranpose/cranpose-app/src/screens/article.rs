use cranpose::prelude::*;
use cranpose_ui::rememberScrollState;

use super::{rememberFrameSeconds, text_style};

const INK: Color = Color::from_rgb_u8(0x11, 0x18, 0x27);
const WORDS: [&str; 16] = [
    "a", "page", "holds", "long", "lines", "that", "scroll", "past", "the", "reader", "while",
    "no", "word", "of", "them", "changes",
];

/// How much text the page holds, in dp and sp before `scale` shrinks it.
#[derive(Clone, Copy, PartialEq)]
pub struct ArticleLoad {
    pub columns: usize,
    /// Paragraphs of a column, those below the window too.
    pub rows: usize,
    /// The least characters of a paragraph; its last word goes past them.
    pub glyphs: usize,
    pub scale: f32,
    /// Scroll speed in dp per second.
    pub speed: f32,
}

/// Columns of long paragraphs, no two alike, that scroll down and up again as
/// one page: a frame moves every text and nothing recomposes.
#[composable]
pub fn ArticleScreen(load: ArticleLoad) {
    let seconds = rememberFrameSeconds();
    let scroll = rememberScrollState!();
    LaunchedEffect((), async move |scope| {
        let clock = scope.runtime().frame_clock();
        loop {
            clock.next_frame().await;
            let end = scroll.max_value();
            if end > 0.0 {
                let way = (seconds.get_non_reactive() * load.speed) % (2.0 * end);
                scroll.scroll_to(end - (way - end).abs());
            }
        }
    });
    Row(
        Modifier::empty()
            .fill_max_width()
            .weight(1.0)
            .vertical_scroll(scroll, false)
            .padding(12.0 * load.scale),
        RowSpec::new().horizontal_arrangement(LinearArrangement::spaced_by(24.0 * load.scale)),
        move || {
            for column in 0..load.columns {
                Column(
                    Modifier::empty().weight(1.0),
                    ColumnSpec::new()
                        .vertical_arrangement(LinearArrangement::spaced_by(12.0 * load.scale)),
                    move || {
                        for row in 0..load.rows {
                            Text(
                                paragraph(row * load.columns + column, load.glyphs),
                                Modifier::empty().fill_max_width(),
                                text_style(14.0 * load.scale, INK, false),
                            );
                        }
                    },
                );
            }
        },
    );
}

fn paragraph(index: usize, glyphs: usize) -> String {
    let mut text = format!("{}.", index + 1);
    let mut word = index % WORDS.len();
    while text.len() < glyphs {
        text.push(' ');
        text.push_str(WORDS[word]);
        // Passes every word before it comes to one again.
        word = (word * 5 + 2 * index + 1) % WORDS.len();
    }
    text
}
