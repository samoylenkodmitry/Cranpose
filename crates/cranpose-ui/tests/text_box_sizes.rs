use std::rc::Rc;

use cranpose_ui::{
    AppContext, PreparedTextLayout, Size, TextLayoutOptions, TextOverflow, TextStyle,
    prepare_text_layout,
    text::{
        AnnotatedString, LineHeightAlignment, LineHeightMode, LineHeightStyle, LineHeightTrim,
        ParagraphStyle, SpanStyle, TextUnit,
    },
};

use crate::text_contract::{CHAR_WIDTH, FONT_SIZE_SP, contract_style, layout_lines};

const SIX_CHARS_WIDE: f32 = 6.0 * CHAR_WIDTH;

fn laid_out(text: &str, options: TextLayoutOptions, max_width: f32) -> Rc<PreparedTextLayout> {
    let text = AnnotatedString::from(text);
    AppContext::new()
        .enter(|| prepare_text_layout(&text, &contract_style(), options, Some(max_width)))
}

// The height of `text` in `style` with at least `min_lines` lines.
fn height_of(text: &AnnotatedString, style: &TextStyle, min_lines: usize) -> f32 {
    let options = TextLayoutOptions {
        min_lines,
        ..TextLayoutOptions::default()
    };
    AppContext::new().enter(|| {
        prepare_text_layout(text, style, options, None)
            .size()
            .height
    })
}

#[test]
fn visible_overflow_wraps_and_measures_as_clipped_text_does() {
    let text = "aaaa bbb\nccccccccc dd";
    for (soft_wrap, max_lines) in [(true, usize::MAX), (true, 2), (false, usize::MAX)] {
        let [clipped, visible] = [TextOverflow::Clip, TextOverflow::Visible].map(|overflow| {
            let options = TextLayoutOptions {
                overflow,
                soft_wrap,
                max_lines,
                min_lines: 1,
            };
            laid_out(text, options, SIX_CHARS_WIDE)
        });

        assert_eq!(layout_lines(&visible), layout_lines(&clipped));
        assert_eq!(visible.size(), clipped.size());
        assert_eq!(visible.did_overflow(), clipped.did_overflow());
        // "aaaa", "bbb", "cccccc" and "ccc dd" where the text wraps.
        let lines = match (soft_wrap, max_lines) {
            (true, usize::MAX) => 4,
            _ => 2,
        };
        assert_eq!(visible.layout.line_count(), lines);
    }
}

#[test]
fn a_wrapped_box_is_as_wide_as_its_widest_line_within_the_width_it_may_take() {
    let options = TextLayoutOptions::default();

    let short = laid_out("aaaa bb ccc", options, SIX_CHARS_WIDE);
    let broken_word = laid_out("aaaaaaaa", options, SIX_CHARS_WIDE);
    let unwrapped = laid_out(
        "aaaaaaaa",
        TextLayoutOptions {
            soft_wrap: false,
            ..options
        },
        SIX_CHARS_WIDE,
    );

    // "aaaa" and "bb ccc": the space at which the first line ends takes none.
    assert_eq!(short.size(), Size::new(SIX_CHARS_WIDE, 2.0 * FONT_SIZE_SP));
    let narrower = laid_out("aaaa bb ccc", options, 5.0 * CHAR_WIDTH);
    assert_eq!(
        narrower.size(),
        Size::new(4.0 * CHAR_WIDTH, 3.0 * FONT_SIZE_SP)
    );
    assert_eq!(broken_word.size(), short.size());
    assert_eq!(unwrapped.size(), Size::new(SIX_CHARS_WIDE, FONT_SIZE_SP));
}

#[test]
fn an_empty_text_takes_the_height_of_its_minimum_lines() {
    let of_lines = |text, min_lines| {
        let options = TextLayoutOptions {
            min_lines,
            ..TextLayoutOptions::default()
        };
        laid_out(text, options, SIX_CHARS_WIDE).size()
    };

    assert_eq!(of_lines("", 1), Size::new(0.0, FONT_SIZE_SP));
    assert_eq!(of_lines("", 3), Size::new(0.0, 3.0 * FONT_SIZE_SP));
    assert_eq!(of_lines("", 3).height, of_lines("a\na\na", 1).height);
    assert_eq!(of_lines("\n", 3).height, of_lines("a\na\na", 1).height);
}

#[test]
fn minimum_lines_are_lines_of_the_style_whatever_the_size_of_the_text() {
    let style = contract_style();
    let sized = |text: &str, size| {
        let span = SpanStyle {
            font_size: TextUnit::Sp(size),
            ..SpanStyle::default()
        };
        AnnotatedString::builder()
            .push_style(span)
            .append(text)
            .pop()
            .to_annotated_string()
    };

    // A line of twice the size leaves room for one line of the style.
    let tall = sized("aaaa", 2.0 * FONT_SIZE_SP);
    assert_eq!(height_of(&tall, &style, 1), 2.0 * FONT_SIZE_SP);
    assert_eq!(height_of(&tall, &style, 2), 2.0 * FONT_SIZE_SP);
    assert_eq!(height_of(&tall, &style, 3), 3.0 * FONT_SIZE_SP);
    // Two lines of half the size are as tall as one of the style.
    let small = sized("aaaa\nbbbb", 0.5 * FONT_SIZE_SP);
    assert_eq!(height_of(&small, &style, 1), FONT_SIZE_SP);
    assert_eq!(height_of(&small, &style, 2), 2.0 * FONT_SIZE_SP);
}

#[test]
fn minimum_lines_trim_the_first_and_the_last_line_alone() {
    let style = TextStyle {
        paragraph_style: ParagraphStyle {
            line_height: TextUnit::Em(3.0),
            line_height_style: Some(LineHeightStyle {
                alignment: LineHeightAlignment::Center,
                trim: LineHeightTrim::Both,
                mode: LineHeightMode::Fixed,
            }),
            ..ParagraphStyle::default()
        },
        ..contract_style()
    };

    let three = height_of(&AnnotatedString::from("a\na\na"), &style, 1);

    assert_eq!(three, 7.0 * FONT_SIZE_SP);
    assert_eq!(height_of(&AnnotatedString::from("a"), &style, 3), three);
}
