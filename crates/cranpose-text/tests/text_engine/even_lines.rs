// Even line breaking takes the lines Android's optimal line breaker does.
// Each test's lines were found by scoring every way to break its words.

use cranpose_text::{
    FontFamilyResolver, Hyphens, LineBreak, ParagraphStyle, TextAlign, TextLayout,
    TextLayoutOptions,
};

use crate::fonts::{TEST_MONO, lay_out, line_texts, typeface};

// The advance of every character at 16 pixels.
const CHAR: f32 = 9.6;

fn layout(text: &str, paragraph: &ParagraphStyle, chars: f32) -> TextLayout {
    let resolver = FontFamilyResolver::new([typeface(TEST_MONO)]);
    let options = TextLayoutOptions::default();
    // The sum of the advances may fall short of or pass whole characters.
    lay_out(&resolver, text, paragraph, chars * CHAR + 0.01, options)
}

fn style(line_break: LineBreak, text_align: TextAlign) -> ParagraphStyle {
    ParagraphStyle {
        line_break,
        text_align,
        ..ParagraphStyle::default()
    }
}

#[test]
fn a_paragraph_leaves_its_last_line_short_to_fill_the_lines_before() {
    let text = "aaaaa bbbbb ccc dddd e f gg";
    let paragraph = style(LineBreak::PARAGRAPH, TextAlign::Start);

    let laid = layout(text, &paragraph, 12.0);

    assert_eq!(
        line_texts(&laid, text),
        ["aaaaa bbbbb ", "ccc dddd e f ", "gg"]
    );
}

#[test]
fn a_heading_fills_its_last_line_like_the_others() {
    let text = "aaaaa bbbbb ccc dddd e f gg";
    let heading = style(LineBreak::HEADING, TextAlign::Start);

    let laid = layout(text, &heading, 12.0);

    assert_eq!(
        line_texts(&laid, text),
        ["aaaaa bbbbb ", "ccc dddd ", "e f gg"]
    );
}

#[test]
fn a_justified_line_shrinks_its_spaces_to_take_one_more_word() {
    let text = "a bb cccc d e fff ggggggg hh";
    let paragraph = |align| style(LineBreak::PARAGRAPH, align);

    let ragged = layout(text, &paragraph(TextAlign::Start), 12.0);
    let justified = layout(text, &paragraph(TextAlign::Justify), 12.0);

    assert_eq!(
        line_texts(&ragged, text),
        ["a bb cccc ", "d e fff ", "ggggggg hh"]
    );
    assert_eq!(
        line_texts(&justified, text),
        ["a bb cccc d e ", "fff ggggggg ", "hh"]
    );
    // Thirteen characters in the width of twelve: four spaces share the loss.
    let width = 12.0 * CHAR + 0.01;
    assert!((justified.line_right(0) - width).abs() < 0.01);
    let bb = justified.horizontal_position_on_line(0, 2);
    assert!((bb - (2.0 * CHAR - 0.25 * (13.0 * CHAR - width))).abs() < 0.01);
    assert!((justified.width() - width).abs() < 0.01);
    assert!(!justified.did_overflow_width());
}

#[test]
fn a_word_wider_than_the_line_breaks_inside_and_leaves_the_other_lines_even() {
    let text = "aaa bbb ccccccccccccc ddd eee";

    let laid = layout(text, &style(LineBreak::PARAGRAPH, TextAlign::Start), 7.0);

    let lines = line_texts(&laid, text);
    assert_eq!(lines.concat(), text);
    assert_eq!(lines[0], "aaa bbb ");
    assert_eq!(lines.last(), Some(&"ddd eee"));
}

#[test]
fn a_last_line_starts_between_words_after_a_hyphen_it_could_start_at() {
    let text = "aaaa under-standing xx yy";
    let paragraph = ParagraphStyle {
        hyphens: Hyphens::Auto,
        ..style(LineBreak::PARAGRAPH, TextAlign::Start)
    };

    let laid = layout(text, &paragraph, 16.0);

    assert_eq!(
        line_texts(&laid, text),
        ["aaaa under-", "standing xx ", "yy"]
    );
}
