//! Content inside a line of text: the room its placeholder takes, where the
//! content sits in it, and what cuts it off.

use cranpose_core::collections::map::HashMap;
use cranpose_ui::{
    BasicTextWithInlineContent, Box, BoxSpec, InlineTextContent, LayoutBox, LayoutTree, Modifier,
    Size, TextLayoutOptions, TextOverflow, run_test_composition,
    text::{
        AnnotatedString, Placeholder, PlaceholderVerticalAlign, SpanStyle, TextUnit,
        annotated_string::Builder,
    },
};

use crate::{
    text_contract::{CHAR_WIDTH, FONT_SIZE_SP, contract_style, layout_lines},
    text_measured_layout_integration::layout_composition,
};

const TEXT: &str = "text";
const CONTENT: &str = "content";
const ALTERNATE: &str = "a b c";
// The font's ascent, 0.8 of its size.
const ASCENT: f32 = 0.8 * FONT_SIZE_SP;

const ALIGNMENTS: [PlaceholderVerticalAlign; 7] = [
    PlaceholderVerticalAlign::AboveBaseline,
    PlaceholderVerticalAlign::Top,
    PlaceholderVerticalAlign::Bottom,
    PlaceholderVerticalAlign::Center,
    PlaceholderVerticalAlign::TextTop,
    PlaceholderVerticalAlign::TextBottom,
    PlaceholderVerticalAlign::TextCenter,
];

fn room(
    chars: f32,
    height: f32,
    placeholder_vertical_align: PlaceholderVerticalAlign,
) -> Placeholder {
    Placeholder {
        width: TextUnit::Sp(chars * CHAR_WIDTH),
        height: TextUnit::Sp(height),
        placeholder_vertical_align,
    }
}

struct LaidOut {
    boxes: LayoutTree,
    lines: Vec<String>,
}

// `text` laid out up to `max_width`, with content in `placeholder` for the
// id `known`.
fn laid_out(
    text: Builder,
    placeholder: Placeholder,
    options: TextLayoutOptions,
    max_width: f32,
) -> LaidOut {
    let text = text.to_annotated_string();
    let mut composition = run_test_composition(move || {
        let content = InlineTextContent::new(placeholder, |alternate_text| {
            assert_eq!(alternate_text, ALTERNATE, "the content reads its text");
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .content_description(CONTENT),
                BoxSpec::default(),
                || {},
            );
        });
        let inline_content: HashMap<_, _> = [("known".to_owned(), content)].into_iter().collect();
        BasicTextWithInlineContent(
            text.clone(),
            Modifier::empty().content_description(TEXT),
            contract_style(),
            options,
            inline_content,
        );
    });
    let viewport = Size {
        width: max_width,
        height: 400.0,
    };
    let boxes = layout_composition(&mut composition, viewport);
    LaidOut {
        lines: lines(&boxes),
        boxes,
    }
}

fn find<'a>(node: &'a LayoutBox, tag: &str) -> Option<&'a LayoutBox> {
    let description = node
        .node_data
        .semantics()
        .and_then(|config| config.content_description.as_deref());
    if description == Some(tag) {
        return Some(node);
    }
    node.children.iter().find_map(|child| find(child, tag))
}

// Where `tag` sits: its left and top edges, width and height.
fn place(layout: &LaidOut, tag: &str) -> Option<[f32; 4]> {
    find(layout.boxes.root(), tag).map(|node| {
        let rect = node.rect;
        [rect.x, rect.y, rect.width, rect.height]
    })
}

fn lines(boxes: &LayoutTree) -> Vec<String> {
    let text = &find(boxes.root(), TEXT).expect("the text").children[0];
    let prepared = text.node_data.modifier_slices().measured_text_layout();
    layout_lines(&prepared.expect("the text is measured"))
}

#[test]
fn content_sits_in_its_line_as_its_alignment_asks() {
    let large = SpanStyle {
        font_size: TextUnit::Sp(2.0 * FONT_SIZE_SP),
        ..SpanStyle::default()
    };
    let tops = ALIGNMENTS.map(|align| {
        let text = AnnotatedString::builder()
            .push_style(large.clone())
            .append("A")
            .pop()
            .append("b")
            .append_inline_content("known", ALTERNATE)
            .append("c");
        let layout = laid_out(
            text,
            room(3.0, 4.0, align),
            TextLayoutOptions::default(),
            200.0,
        );
        assert_eq!(
            place(&layout, TEXT),
            Some([0.0, 0.0, 7.0 * CHAR_WIDTH, 2.0 * FONT_SIZE_SP])
        );
        let [left, top, width, height] = place(&layout, CONTENT).expect("the content");
        assert_eq!(
            [left, width, height],
            [3.0 * CHAR_WIDTH, 3.0 * CHAR_WIDTH, 4.0]
        );
        top
    });

    // The line's baseline is 16 below its top. The text beside the content
    // is 8 above it and 2 below it.
    assert_eq!(tops, [12.0, 0.0, 16.0, 8.0, 8.0, 14.0, 11.0]);
}

#[test]
fn content_taller_than_the_text_grows_its_line() {
    let height = 3.0 * FONT_SIZE_SP;
    let places = ALIGNMENTS.map(|align| {
        let text = AnnotatedString::builder()
            .append("ab\n")
            .append_inline_content("known", ALTERNATE)
            .append("\nc");
        let layout = laid_out(
            text,
            room(2.0, height, align),
            TextLayoutOptions::default(),
            200.0,
        );
        let [_, _, _, whole] = place(&layout, TEXT).expect("the text");
        let [left, top, _, content] = place(&layout, CONTENT).expect("the content");
        assert_eq!([left, content], [0.0, height]);
        [top, whole]
    });

    // Above the baseline the line keeps its descent below the content.
    let above_baseline = [FONT_SIZE_SP, 6.0 * FONT_SIZE_SP - ASCENT];
    let rest = [FONT_SIZE_SP, 5.0 * FONT_SIZE_SP];
    assert_eq!(places[0], above_baseline);
    assert_eq!(places[1..], [rest; 6]);
}

#[test]
fn content_wraps_whole_whatever_its_alternate_text_holds() {
    let text = || {
        AnnotatedString::builder()
            .append("ab")
            .append_inline_content("known", ALTERNATE)
            .append("cd")
    };
    let wrapped = |chars: f32| {
        let placeholder = room(3.0, 5.0, PlaceholderVerticalAlign::Top);
        let layout = laid_out(
            text(),
            placeholder,
            TextLayoutOptions::default(),
            chars * CHAR_WIDTH,
        );
        let [left, top, ..] = place(&layout, CONTENT).expect("the content");
        (layout.lines, [left / CHAR_WIDTH, top / FONT_SIZE_SP])
    };
    let expected = |lines: &[&str], place| {
        let lines: Vec<_> = lines.iter().map(|line| (*line).to_owned()).collect();
        (lines, place)
    };

    assert_eq!(wrapped(7.0), expected(&["aba b ccd"], [2.0, 0.0]));
    assert_eq!(wrapped(5.0), expected(&["aba b c", "cd"], [2.0, 0.0]));
    assert_eq!(wrapped(4.0), expected(&["ab", "a b c", "cd"], [0.0, 1.0]));
}

#[test]
fn content_past_the_last_line_or_under_the_ellipsis_is_not_placed() {
    let shown = |before: &str, overflow| {
        let text = AnnotatedString::builder()
            .append(before)
            .append_inline_content("known", ALTERNATE)
            .append(" and more words");
        let options = TextLayoutOptions {
            overflow,
            max_lines: 1,
            ..TextLayoutOptions::default()
        };
        let placeholder = room(3.0, 5.0, PlaceholderVerticalAlign::Top);
        let layout = laid_out(text, placeholder, options, 8.0 * CHAR_WIDTH);
        place(&layout, CONTENT).is_some()
    };

    assert!(shown("ab ", TextOverflow::Clip));
    assert!(!shown("abcd efgh ", TextOverflow::Clip));
    assert!(shown("ab ", TextOverflow::Ellipsis));
    assert!(!shown("abcd ef ", TextOverflow::Ellipsis));
}

#[test]
fn an_id_without_content_shows_its_alternate_text() {
    let text = AnnotatedString::builder()
        .append("ab")
        .append_inline_content("unknown", ALTERNATE);
    let placeholder = room(1.0, 40.0, PlaceholderVerticalAlign::Top);
    let layout = laid_out(text, placeholder, TextLayoutOptions::default(), 200.0);

    assert_eq!(place(&layout, CONTENT), None);
    assert_eq!(
        place(&layout, TEXT),
        Some([0.0, 0.0, 7.0 * CHAR_WIDTH, FONT_SIZE_SP])
    );
    assert_eq!(layout.lines, ["aba b c"]);
}

#[test]
fn content_shrinks_with_a_text_that_shrinks_to_fit() {
    let text = AnnotatedString::builder()
        .append("abcd")
        .append_inline_content("known", ALTERNATE);
    let options = TextLayoutOptions {
        overflow: TextOverflow::ScaleDown {
            min_font_size_sp: 1.0,
        },
        soft_wrap: false,
        ..TextLayoutOptions::default()
    };
    let placeholder = room(4.0, FONT_SIZE_SP, PlaceholderVerticalAlign::Top);
    let layout = laid_out(text, placeholder, options, 4.0 * CHAR_WIDTH);

    assert_eq!(
        place(&layout, CONTENT),
        Some([2.0 * CHAR_WIDTH, 0.0, 2.0 * CHAR_WIDTH, 0.5 * FONT_SIZE_SP]),
        "half of the text and half of the room fill the width"
    );
}

#[test]
fn a_string_added_to_another_brings_the_room_of_its_content() {
    let with_room = AnnotatedString::builder()
        .append("ab")
        .append_inline_content("given", ALTERNATE)
        .append("cd")
        .to_annotated_string()
        .with_placeholders(|_, _| Some(room(2.0, 5.0, PlaceholderVerticalAlign::Top)));
    let content_starts = |text: Builder, chars: f32| {
        let placeholder = room(3.0, 5.0, PlaceholderVerticalAlign::Top);
        let layout = laid_out(text, placeholder, TextLayoutOptions::default(), 200.0);
        let sides = place(&layout, CONTENT).map(|[left, _, width, _]| (left, width));
        assert_eq!(sides, Some((chars * CHAR_WIDTH, 3.0 * CHAR_WIDTH)));
    };

    let content = |text: Builder| text.append_inline_content("known", ALTERNATE);
    let text = || AnnotatedString::builder().append("x");
    content_starts(content(text().append_annotated(&with_room)), 7.0);
    let part = text().append_annotated_subsequence(&with_room, 1..7);
    content_starts(content(part), 4.0);
    content_starts(content(text()).append_annotated(&with_room), 1.0);
}
