use cranpose_text::{
    CaretDirection, FontFamily, FontFamilyResolver, LayoutInput, ParagraphLengths, ParagraphStyle,
    ShapingSpan, TextAlign, TextLayout, TextLayoutOptions, TextLayouter,
};
use cranpose_ui_graphics::Rect;

use crate::fonts::{ARABIC_VF, ROBOTO, span, typeface};

const TEXT: &str = "The quick brown fox jumps over the lazy dog";

fn layout(
    resolver: &FontFamilyResolver,
    text: &str,
    spans: &[ShapingSpan<'_>],
    align: TextAlign,
    width: f32,
) -> TextLayout {
    layout_between(resolver, text, spans, align, (0.0, width))
}

fn layout_between(
    resolver: &FontFamilyResolver,
    text: &str,
    spans: &[ShapingSpan<'_>],
    align: TextAlign,
    (min_width, max_width): (f32, f32),
) -> TextLayout {
    let paragraph = ParagraphStyle {
        text_align: align,
        ..ParagraphStyle::default()
    };
    TextLayouter::default().layout(
        &LayoutInput {
            text,
            spans,
            placeholders: None,
            paragraph: &paragraph,
            lengths: ParagraphLengths::default(),
            min_width,
            max_width,
            options: TextLayoutOptions::default(),
        },
        resolver,
    )
}

fn plain(resolver: &FontFamilyResolver, text: &str, align: TextAlign, width: f32) -> TextLayout {
    let family = FontFamily::Default;
    layout(
        resolver,
        text,
        &[span(0..text.len(), &family, 400)],
        align,
        width,
    )
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn justified_lines_fill_the_width_except_the_last() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);

    let laid = plain(&resolver, TEXT, TextAlign::Justify, 150.0);
    // Wrapped lines take the widest of them, which the others stretch to.
    let width = laid.width();

    let last = laid.line_count() - 1;
    assert!(last > 0);
    for line in 0..last {
        assert!(close(laid.line_left(line), 0.0) && close(laid.line_right(line), width));
        // The last visible character ends at the right edge.
        let end = laid.line_visible_end(line);
        let last_char = TEXT
            .get(..end)
            .and_then(|before| before.char_indices().next_back())
            .map(|(at, _)| at)
            .expect("a visible character");
        let bounds = laid.bounding_box(last_char);
        assert!(
            close(bounds.x + bounds.width, width),
            "line {line}: {bounds:?}"
        );
    }
    assert!(laid.line_right(last) < width);
}

#[test]
fn a_justified_line_that_fits_exactly_stretches_at_a_wider_held_width() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let text = "aaa bbb ccc";
    let start = plain(&resolver, text, TextAlign::Start, 60.0);
    assert_eq!(start.line_visible_end(0), "aaa bbb".len());
    let exact = start.line_right(0);

    // Wrapped lines stretch to a width the min fixes.
    let family = FontFamily::Default;
    let spans = [span(0..text.len(), &family, 400)];
    let fixed = |width| layout_between(&resolver, text, &spans, TextAlign::Justify, (width, width));
    let mut laid = fixed(exact);
    assert_eq!(laid.line_visible_end(0), "aaa bbb".len());
    assert!(close(laid.line_right(0), exact));
    let wider = exact + 5.0;
    assert!(laid.holds(wider, wider));
    laid.align(wider, wider, TextAlign::Justify);

    assert!(close(laid.line_right(0), wider), "{}", laid.line_right(0));
    let fresh = fixed(wider);
    assert!(close(laid.line_right(0), fresh.line_right(0)));
}

#[test]
fn aligning_a_justified_layout_again_takes_its_stretch_off() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let mut laid = plain(&resolver, TEXT, TextAlign::Justify, 150.0);
    let start = plain(&resolver, TEXT, TextAlign::Start, 150.0);

    laid.align(0.0, 150.0, TextAlign::Start);

    for line in 0..laid.line_count() {
        assert!(
            close(laid.line_right(line), start.line_right(line)),
            "line {line}: {} against {}",
            laid.line_right(line),
            start.line_right(line)
        );
    }
}

#[test]
fn a_baseline_shift_raises_the_span() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let family = FontFamily::Default;
    let spans = [
        span(0..2, &family, 400),
        ShapingSpan {
            baseline_shift: 5.0,
            ..span(2..3, &family, 400)
        },
    ];

    let laid = layout(&resolver, "xyz", &spans, TextAlign::Start, f32::INFINITY);

    let baseline = laid.line_baseline(0);
    let heights: Vec<f32> = laid
        .glyph_runs(0)
        .flat_map(|run| run.positions().map(|glyph| glyph.y).collect::<Vec<_>>())
        .collect();
    assert!(close(heights[0], baseline), "{heights:?}");
    assert!(
        close(*heights.last().expect("glyphs"), baseline - 5.0),
        "{heights:?}"
    );
}

#[test]
fn a_character_box_and_a_caret_sit_between_its_caret_positions() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let laid = plain(&resolver, "abc", TextAlign::Start, f32::INFINITY);
    let caret = |offset| laid.horizontal_position(offset, CaretDirection::Primary);

    let bounds = laid.bounding_box(1);
    let cursor = laid.cursor_rect(2);

    assert!(close(bounds.x, caret(1)) && close(bounds.x + bounds.width, caret(2)));
    assert!(close(bounds.y, laid.line_top(0)) && close(bounds.height, laid.line_bottom(0)));
    assert!(close(cursor.x, caret(2)) && close(cursor.width, 0.0));
    assert!(
        close(laid.bounding_box(3).width, 0.0),
        "the end has no character"
    );
}

#[test]
fn a_selection_takes_a_rectangle_per_line_and_per_direction() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(ARABIC_VF)]);
    let wrapped = plain(&resolver, TEXT, TextAlign::Start, 150.0);
    let mixed_text = "abc مرحبا def";
    let mixed = plain(&resolver, mixed_text, TextAlign::Start, f32::INFINITY);
    let mut rects: Vec<Rect> = Vec::new();

    wrapped.selection_rects(4, wrapped.line_end(0) + 3, &mut rects);
    assert_eq!(rects.len(), 2, "{rects:?}");
    assert!(close(rects[1].x, wrapped.line_left(1)));
    assert!(rects[0].y < rects[1].y);

    rects.clear();
    // From "c" into the Arabic word: the left-to-right part and the
    // right-to-left part are apart on the line.
    mixed.selection_rects(2, "abc مر".len(), &mut rects);
    assert_eq!(rects.len(), 2, "{rects:?}");
}

// The width of each line of a selection is the sum of its characters'.
#[test]
fn a_selection_is_as_wide_as_its_characters() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(ARABIC_VF)]);
    let family = FontFamily::Default;
    for (text, align, width, letter_spacing) in [
        (TEXT, TextAlign::Start, 150.0, None),
        (TEXT, TextAlign::Justify, 150.0, None),
        (TEXT, TextAlign::Justify, 150.0, Some(1.5)),
        ("one\n\ntwo three", TextAlign::Center, 80.0, None),
        (
            "abc مرحبا def مرحبا",
            TextAlign::Start,
            f32::INFINITY,
            Some(0.7),
        ),
        ("مرحبا abc مرحبا بالعالم 123", TextAlign::End, 90.0, None),
    ] {
        let spaced = ShapingSpan {
            letter_spacing,
            ..span(0..text.len(), &family, 400)
        };
        let laid = layout(&resolver, text, &[spaced], align, width);
        let offsets: Vec<usize> = (0..=text.len())
            .filter(|at| text.is_char_boundary(*at))
            .collect();
        let covered = |start: usize, end: usize| {
            let mut rects: Vec<Rect> = Vec::new();
            laid.selection_rects(start, end, &mut rects);
            let mut lines = vec![0.0; laid.line_count()];
            for rect in rects {
                lines[laid.line_for_vertical_position(rect.y + 1.0)] += rect.width;
            }
            lines
        };
        for (first, &start) in offsets.iter().enumerate() {
            let mut sum = vec![0.0; laid.line_count()];
            for pair in offsets[first..].windows(2) {
                for (line, width) in sum.iter_mut().zip(covered(pair[0], pair[1])) {
                    *line += width;
                }
                let whole = covered(start, pair[1]);
                assert!(
                    whole.iter().zip(&sum).all(|(a, b)| close(*a, *b)),
                    "{start}..{} of {text:?}: {whole:?} against {sum:?}",
                    pair[1]
                );
            }
        }
    }
}

#[test]
fn a_caret_stands_at_the_edges_of_the_characters_beside_it() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(ARABIC_VF)]);
    for (text, align, width, right_to_left) in [
        (TEXT, TextAlign::Start, 150.0, false),
        (TEXT, TextAlign::Justify, 150.0, false),
        ("مرحبا بالعالم", TextAlign::Start, 400.0, true),
    ] {
        let laid = plain(&resolver, text, align, width);
        for (offset, character) in text.char_indices() {
            let line = laid.line_for_offset(offset);
            let glyph = laid.bounding_box(offset);
            let (left, right) = (glyph.x, glyph.x + glyph.width);
            let (before, after) = if right_to_left {
                (right, left)
            } else {
                (left, right)
            };
            let caret = |at| laid.horizontal_position_on_line(line, at);
            let end = offset + character.len_utf8();
            assert!(close(caret(offset), before), "before {offset} of {text:?}");
            assert!(close(caret(end), after), "after {offset} of {text:?}");
        }
    }
}

#[test]
fn the_word_around_an_offset_runs_between_word_boundaries() {
    let text = "Hello, wide world";

    assert_eq!(cranpose_text::word_boundary(text, 2), 0..5);
    assert_eq!(cranpose_text::word_boundary(text, 7), 7..11);
    assert_eq!(cranpose_text::word_boundary(text, 9), 7..11);
    assert_eq!(
        cranpose_text::word_boundary(text, text.len()),
        12..text.len()
    );
}
