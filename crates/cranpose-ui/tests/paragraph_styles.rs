use std::rc::Rc;

use cranpose_ui::{
    AppContext, PreparedTextLayout, TextLayoutOptions, TextOverflow, prepare_text_layout,
    text::{
        AnnotatedString, LineBreak, LineHeightStyle, LineHeightTrim, ParagraphStyle, TextAlign,
        TextDirection, TextIndent, TextStyle, TextUnit,
    },
};

use crate::text_contract::{CHAR_WIDTH, FONT_SIZE_SP, contract_style, layout_lines};

type Part = (&'static str, Option<ParagraphStyle>);

fn text_of(parts: &[Part]) -> AnnotatedString {
    parts
        .iter()
        .fold(
            AnnotatedString::builder(),
            |builder, (text, style)| match style {
                Some(style) => builder
                    .push_paragraph_style(style.clone())
                    .append(text)
                    .pop(),
                None => builder.append(text),
            },
        )
        .to_annotated_string()
}

fn aligned(align: TextAlign) -> Option<ParagraphStyle> {
    Some(ParagraphStyle {
        text_align: align,
        ..ParagraphStyle::default()
    })
}

fn style_aligned(align: TextAlign) -> TextStyle {
    let mut style = contract_style();
    style.paragraph_style.text_align = align;
    style
}

fn laid_out(
    text: &AnnotatedString,
    style: &TextStyle,
    options: TextLayoutOptions,
    max_width: f32,
) -> Rc<PreparedTextLayout> {
    prepare_text_layout(text, style, options, Some(max_width))
}

// Each line of `prepared`: its text, left and right edges, top, baseline and
// bottom.
fn line_places(prepared: &PreparedTextLayout) -> Vec<(String, [f32; 5])> {
    let layout = &prepared.layout;
    layout_lines(prepared)
        .into_iter()
        .enumerate()
        .map(|(line, text)| {
            let place = [
                layout.line_left(line),
                layout.line_right(line),
                layout.line_top(line),
                layout.line_baseline(line),
                layout.line_bottom(line),
            ];
            (text, place)
        })
        .collect()
}

#[test]
fn a_paragraph_style_starts_a_line_and_aligns_over_the_style_of_the_text() {
    let text = text_of(&[
        ("aaaaaa", None),
        ("bb", aligned(TextAlign::Center)),
        ("cc", None),
        ("dd", aligned(TextAlign::Right)),
    ]);
    let lefts = |align| {
        AppContext::new().enter(|| {
            let options = TextLayoutOptions::default();
            let prepared = laid_out(&text, &style_aligned(align), options, 100.0);
            assert_eq!(layout_lines(&prepared), ["aaaaaa", "bb", "cc", "dd"]);
            assert_eq!(prepared.size().width, 6.0 * CHAR_WIDTH);
            assert_eq!(prepared.size().height, 4.0 * FONT_SIZE_SP);
            (0..4)
                .map(|line| prepared.layout.line_left(line) / CHAR_WIDTH)
                .collect::<Vec<_>>()
        })
    };

    assert_eq!(lefts(TextAlign::Unspecified), [0.0, 2.0, 0.0, 4.0]);
    assert_eq!(lefts(TextAlign::End), [0.0, 2.0, 4.0, 4.0]);
}

// Styles that change every setting layout reads, each for one paragraph.
fn paragraphs() -> [Part; 5] {
    let style = |change: fn(&mut ParagraphStyle)| {
        let mut style = ParagraphStyle::default();
        change(&mut style);
        Some(style)
    };
    [
        ("plain words that wrap", None),
        (
            "tall lines of text",
            style(|style| style.line_height = TextUnit::Sp(2.0 * FONT_SIZE_SP)),
        ),
        (
            "indented lines of text",
            style(|style| {
                style.text_indent = Some(TextIndent {
                    first_line: TextUnit::Sp(CHAR_WIDTH),
                    rest_line: TextUnit::Sp(2.0 * CHAR_WIDTH),
                });
            }),
        ),
        (
            "right to left lines",
            style(|style| style.text_direction = TextDirection::Rtl),
        ),
        (
            "a heading breaks evenly",
            style(|style| {
                style.line_break = LineBreak::Heading;
                style.text_align = TextAlign::Justify;
            }),
        ),
    ]
}

#[test]
fn each_paragraph_lays_out_below_the_last_as_it_does_alone() {
    let width = 12.0 * CHAR_WIDTH;
    AppContext::new().enter(|| {
        let options = TextLayoutOptions::default();
        let style = contract_style();
        let whole = laid_out(&text_of(&paragraphs()), &style, options, width);

        let mut expected = Vec::new();
        let mut top = 0.0;
        for (text, own) in paragraphs() {
            let mut style = style.clone();
            style.paragraph_style = own.unwrap_or_default();
            let mut alone = laid_out(&AnnotatedString::from(text), &style, options, width);
            let align = style.paragraph_style.text_align;
            let across = whole.size().width;
            Rc::make_mut(&mut alone).layout.align(across, across, align);
            expected.extend(line_places(&alone).into_iter().map(|(text, place)| {
                let [left, right, line_top, baseline, bottom] = place;
                (
                    text,
                    [left, right, top + line_top, top + baseline, top + bottom],
                )
            }));
            top += alone.size().height;
        }

        assert_eq!(line_places(&whole), expected);
        assert_eq!(whole.size().height, top);
    });
}

#[test]
fn a_width_that_changes_keeps_paragraphs_as_a_new_layout_places_them() {
    let text = text_of(&paragraphs());
    let style = style_aligned(TextAlign::Center);
    let options = TextLayoutOptions::default();
    let shared = AppContext::new();
    for chars in [30.0, 29.5, 18.0, 17.0, 12.0, 11.5, 9.0, 14.0, 40.0] {
        let lay_out = || line_places(&laid_out(&text, &style, options, chars * CHAR_WIDTH));

        assert_eq!(shared.enter(lay_out), AppContext::new().enter(lay_out));
    }
}

#[test]
fn paragraphs_share_the_line_limit() {
    let center = aligned(TextAlign::Center);
    let text = text_of(&[("aaaa bbbb", None), ("cccc dddd", center)]);
    let limited = |max_lines| {
        AppContext::new().enter(|| {
            let options = TextLayoutOptions {
                overflow: TextOverflow::Ellipsis,
                max_lines,
                ..TextLayoutOptions::default()
            };
            let prepared = laid_out(&text, &contract_style(), options, 4.0 * CHAR_WIDTH);
            let layout = &prepared.layout;
            let ellipsized: Vec<_> = (0..layout.line_count())
                .map(|line| layout.is_line_ellipsized(line))
                .collect();
            (ellipsized, prepared.did_overflow())
        })
    };

    assert_eq!(limited(4), (vec![false; 4], false));
    assert_eq!(limited(3), (vec![false, false, true], true));
    // The second paragraph has no line left, and the first is whole.
    assert_eq!(limited(2), (vec![false; 2], true));
    assert_eq!(limited(1), (vec![true], true));
}

#[test]
fn offsets_count_through_the_paragraphs() {
    let text = text_of(&[
        ("aaaa", None),
        ("bb", aligned(TextAlign::Right)),
        ("cccc", None),
    ]);
    AppContext::new().enter(|| {
        let options = TextLayoutOptions::default();
        let prepared = laid_out(&text, &contract_style(), options, 100.0);
        let layout = &prepared.layout;

        let caret = layout.cursor_rect(5);
        assert_eq!((caret.x, caret.y), (3.0 * CHAR_WIDTH, FONT_SIZE_SP));
        assert_eq!(layout.offset_for_position(caret.x + 1.0, caret.y + 1.0), 5);
        assert_eq!(layout.line_for_offset(6), 2);
        let mut rects = Vec::new();
        layout.selection_rects(3, 7, &mut rects);
        let spans: Vec<_> = rects.iter().map(|rect| (rect.x, rect.width)).collect();
        assert_eq!(
            spans,
            [
                (3.0 * CHAR_WIDTH, CHAR_WIDTH),
                (2.0 * CHAR_WIDTH, 2.0 * CHAR_WIDTH),
                (0.0, CHAR_WIDTH)
            ]
        );
    });
}

#[test]
fn a_nested_style_splits_the_paragraph_around_it_and_an_empty_one_is_a_line() {
    let centered = ParagraphStyle {
        text_align: TextAlign::Center,
        ..ParagraphStyle::default()
    };
    let tall = ParagraphStyle {
        line_height: TextUnit::Sp(30.0),
        line_height_style: Some(LineHeightStyle {
            trim: LineHeightTrim::None,
            ..LineHeightStyle::default()
        }),
        ..ParagraphStyle::default()
    };
    let text = AnnotatedString::builder()
        .append("a")
        .push_paragraph_style(centered)
        .append("bb")
        .push_paragraph_style(tall.clone())
        .append("c")
        .pop()
        .append("d")
        .pop()
        .push_paragraph_style(tall)
        .pop()
        .append("eeee")
        .to_annotated_string();

    let lines = AppContext::new().enter(|| {
        let options = TextLayoutOptions::default();
        line_places(&laid_out(&text, &contract_style(), options, 100.0))
    });

    let lefts_and_heights: Vec<_> = lines
        .iter()
        .map(|(text, [left, _, top, _, bottom])| (text.as_str(), left / CHAR_WIDTH, bottom - top))
        .collect();
    assert_eq!(
        lefts_and_heights,
        [
            ("a", 0.0, FONT_SIZE_SP),
            ("bb", 1.0, FONT_SIZE_SP),
            ("c", 1.5, 30.0),
            ("d", 1.5, FONT_SIZE_SP),
            ("", 0.0, 30.0),
            ("eeee", 0.0, FONT_SIZE_SP),
        ]
    );
}
