use cranpose_ui::{
    BasicTextFieldOptions, TextFieldLineLimits,
    text::{ParagraphStyle, TextAlign, TextStyle},
};

use crate::support_text_field::{FocusedField, text_width};

// The width of the field of `FocusedField`.
const FIELD: f32 = 300.0;
const TEXT: &str = "hexcode";
const FIRST_LETTER: &str = "h";

// The caret after a tap behind the first letter, where the text begins `start`
// from the left edge.
fn caret_after_first_letter(align: TextAlign, start: impl Fn(f32) -> f32) -> (usize, usize) {
    let text_style = TextStyle {
        paragraph_style: ParagraphStyle {
            text_align: align,
            ..ParagraphStyle::default()
        },
        ..TextStyle::default()
    };
    let mut field = FocusedField::new(
        TEXT,
        BasicTextFieldOptions {
            text_style,
            line_limits: TextFieldLineLimits::SingleLine,
            ..BasicTextFieldOptions::default()
        },
    );
    let (text, letter) = (
        text_width(&field.shell, TEXT),
        text_width(&field.shell, FIRST_LETTER),
    );
    field.tap_at(start(text) + letter).selection()
}

#[test]
fn a_centered_line_stands_in_the_middle() {
    assert_eq!(
        caret_after_first_letter(TextAlign::Center, |text| (FIELD - text) / 2.0),
        (1, 1)
    );
}

#[test]
fn a_line_at_the_end_stands_at_the_right_edge() {
    assert_eq!(
        caret_after_first_letter(TextAlign::End, |text| FIELD - text),
        (1, 1)
    );
}

#[test]
fn a_line_at_the_start_stands_at_the_left_edge() {
    assert_eq!(caret_after_first_letter(TextAlign::Start, |_| 0.0), (1, 1));
}
