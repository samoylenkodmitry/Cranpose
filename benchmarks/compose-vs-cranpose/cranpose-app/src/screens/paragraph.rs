use std::cell::RefCell;

use cranpose::prelude::*;

use super::text_style;

const INK: Color = Color::from_rgb_u8(0x11, 0x18, 0x27);
const DIGITS: &[u8; 10] = b"0123456789";

/// A single long paragraph whose words hold five digits, one changing each frame.
#[derive(Clone, Copy, PartialEq)]
pub struct ParagraphLoad {
    /// Number of five-digit words in the paragraph.
    pub words: usize,
    /// Distance in words between edits, with wraparound.
    pub jump: usize,
    /// Font size in scaled pixels.
    pub size_sp: f32,
}

struct ParagraphBuffer {
    text: String,
    words: usize,
    last_word: usize,
}

impl ParagraphBuffer {
    fn new(words: usize) -> Self {
        let words = words.max(1);
        let mut text = String::with_capacity(words * 6);
        for index in 0..words {
            if index > 0 {
                text.push(' ');
            }
            let digits = five_digits(index);
            let word = std::str::from_utf8(&digits).expect("ASCII digits are valid UTF-8");
            text.push_str(word);
        }
        Self {
            text,
            words,
            last_word: 0,
        }
    }

    fn text_for_frame(&mut self, frame: u32, jump: usize) -> String {
        let prev = self.last_word;
        let prev_digits = five_digits(prev);
        let prev_word = std::str::from_utf8(&prev_digits).expect("ASCII digits are valid UTF-8");
        let prev_start = prev * 6;
        self.text
            .replace_range(prev_start..prev_start + 5, prev_word);

        let next = (frame as usize).wrapping_mul(jump) % self.words;
        let next_digits = five_digits(frame as usize);
        let next_word = std::str::from_utf8(&next_digits).expect("ASCII digits are valid UTF-8");
        let next_start = next * 6;
        self.text
            .replace_range(next_start..next_start + 5, next_word);
        self.last_word = next;
        self.text.clone()
    }
}

fn five_digits(value: usize) -> [u8; 5] {
    let n = value % 100_000;
    [
        DIGITS[n / 10_000],
        DIGITS[(n / 1_000) % 10],
        DIGITS[(n / 100) % 10],
        DIGITS[(n / 10) % 10],
        DIGITS[n % 10],
    ]
}

/// One long paragraph, one word of which changes every frame.
#[composable]
pub fn ParagraphScreen(load: ParagraphLoad) {
    let frame = rememberMutableStateOf(|| 0u32);
    LaunchedEffect((), async move |scope| {
        let clock = scope.runtime().frame_clock();
        let mut index = 0u32;
        loop {
            clock.next_frame().await;
            index = index.wrapping_add(1);
            frame.set(index);
        }
    });
    let buffer = remember(|| RefCell::new(ParagraphBuffer::new(load.words)));
    Box(
        Modifier::empty().fill_max_width().weight(1.0).padding(12.0),
        BoxSpec::default(),
        move || {
            let current = frame.get();
            let text = buffer.with(|cell| cell.borrow_mut().text_for_frame(current, load.jump));
            Text(
                text,
                Modifier::empty().fill_max_width(),
                text_style(load.size_sp, INK, false),
            );
        },
    );
}
