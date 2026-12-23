use std::rc::Rc;

use cranpose_ui::{
    AppContext, PreparedTextLayout, Size, TextLayoutOptions, TextOverflow, prepare_text_layout,
    text::AnnotatedString,
};

use crate::text_contract::{CHAR_WIDTH, FONT_SIZE_SP, contract_style, layout_lines};

const SIX_CHARS_WIDE: f32 = 6.0 * CHAR_WIDTH;

fn laid_out(text: &str, options: TextLayoutOptions, max_width: f32) -> Rc<PreparedTextLayout> {
    let text = AnnotatedString::from(text);
    AppContext::new()
        .enter(|| prepare_text_layout(&text, &contract_style(), options, Some(max_width)))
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
