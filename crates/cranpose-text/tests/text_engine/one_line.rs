use cranpose_text::{
    CaretDirection, FontFamily, FontFamilyResolver, LayoutInput, LineHeightMode, LineHeightStyle,
    ParagraphLengths, ParagraphStyle, ShapingSpan, TextAlign, TextDirection, TextLayout,
    TextLayoutOptions, TextLayouter, TextOverflow, TextUnit,
};
use cranpose_ui_graphics::Rect;

use crate::fonts::{ARABIC_VF, DEVANAGARI_VF, ROBOTO, TEST_MONO, TEST_WIDE, span, typeface};

fn assert_close(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() < 0.01,
        "{label}: actual={actual} expected={expected}"
    );
}

fn assert_rect_close(actual: Rect, expected: Rect, label: &str) {
    assert_close(actual.x, expected.x, label);
    assert_close(actual.y, expected.y, label);
    assert_close(actual.width, expected.width, label);
    assert_close(actual.height, expected.height, label);
}

fn assert_layout_metrics_parity(actual: &TextLayout, reference: &TextLayout, label: &str) {
    assert_eq!(
        actual.line_count(),
        reference.line_count(),
        "{label}: line_count"
    );
    assert_eq!(
        actual.width().to_bits(),
        reference.width().to_bits(),
        "{label}: width"
    );
    assert_eq!(
        actual.clone().into_body().content_width().to_bits(),
        reference.clone().into_body().content_width().to_bits(),
        "{label}: content_width"
    );
    assert_eq!(
        actual.height().to_bits(),
        reference.height().to_bits(),
        "{label}: height"
    );
    assert_eq!(
        actual.line_advance().to_bits(),
        reference.line_advance().to_bits(),
        "{label}: line_advance"
    );
    assert_eq!(
        actual.did_overflow_width(),
        reference.did_overflow_width(),
        "{label}: did_overflow_width"
    );
    assert_eq!(
        actual.did_overflow_height(),
        reference.did_overflow_height(),
        "{label}: did_overflow_height"
    );
    assert_eq!(
        actual.is_line_ellipsized(0),
        reference.is_line_ellipsized(0),
        "{label}: is_line_ellipsized"
    );
    assert_eq!(
        actual.glyph_reach(),
        reference.glyph_reach(),
        "{label}: glyph_reach"
    );
    assert_eq!(
        actual.baselines(),
        reference.baselines(),
        "{label}: baselines"
    );
    assert_eq!(
        actual.line_top(0),
        reference.line_top(0),
        "{label}: line_top"
    );
    assert_eq!(
        actual.line_bottom(0),
        reference.line_bottom(0),
        "{label}: line_bottom"
    );
    assert_eq!(
        actual.line_left(0),
        reference.line_left(0),
        "{label}: line_left"
    );
    assert_eq!(
        actual.line_right(0),
        reference.line_right(0),
        "{label}: line_right"
    );
    assert_eq!(
        actual.line_start(0),
        reference.line_start(0),
        "{label}: line_start"
    );
    assert_eq!(
        actual.line_end(0),
        reference.line_end(0),
        "{label}: line_end"
    );
    assert_eq!(
        actual.line_visible_end(0),
        reference.line_visible_end(0),
        "{label}: line_visible_end"
    );
    assert_eq!(
        actual.max_widths_kept(0.0),
        reference.max_widths_kept(0.0),
        "{label}: max_widths_kept"
    );
}

fn assert_hit_test_parity(actual: &TextLayout, reference: &TextLayout, text: &str, label: &str) {
    let y = actual.line_baseline(0);
    for (offset, _) in text.char_indices().chain([(text.len(), ' ')]) {
        assert_close(
            actual.horizontal_position(offset, CaretDirection::Primary),
            reference.horizontal_position(offset, CaretDirection::Primary),
            label,
        );
        assert_close(
            actual.horizontal_position(offset, CaretDirection::Secondary),
            reference.horizontal_position(offset, CaretDirection::Secondary),
            label,
        );
        assert_rect_close(
            actual.bounding_box(offset),
            reference.bounding_box(offset),
            label,
        );
        assert_rect_close(
            actual.cursor_rect(offset),
            reference.cursor_rect(offset),
            label,
        );
        let x = actual.horizontal_position(offset, CaretDirection::Primary);
        assert_eq!(
            actual.offset_for_position(x, y),
            reference.offset_for_position(x, y),
            "{label}: offset_for_position({x}, {y})"
        );
    }

    let mut actual_rects = Vec::new();
    let mut ref_rects = Vec::new();
    actual.selection_rects(0, text.len(), &mut actual_rects);
    reference.selection_rects(0, text.len(), &mut ref_rects);
    assert_eq!(
        actual_rects.len(),
        ref_rects.len(),
        "{label}: selection_rects len"
    );
    for (actual_rect, ref_rect) in actual_rects.into_iter().zip(ref_rects) {
        assert_rect_close(actual_rect, ref_rect, label);
    }
}

fn assert_full_parity(actual: &TextLayout, reference: &TextLayout, text: &str, label: &str) {
    assert_layout_metrics_parity(actual, reference, label);
    assert_hit_test_parity(actual, reference, text, label);
}

fn layout_spans(
    resolver: &FontFamilyResolver,
    text: &str,
    spans: &[ShapingSpan<'_>],
    (paragraph, lengths): (&ParagraphStyle, ParagraphLengths),
    widths: (f32, f32),
    options: TextLayoutOptions,
) -> TextLayout {
    TextLayouter::default().layout(
        &LayoutInput {
            text,
            spans,
            placeholders: None,
            paragraph,
            lengths,
            min_width: widths.0,
            max_width: widths.1,
            options,
        },
        resolver,
    )
}

fn single_and_split_layouts(
    resolver: &FontFamilyResolver,
    text: &str,
    split: usize,
    (size, paragraph, lengths): (f32, &ParagraphStyle, ParagraphLengths),
    widths: (f32, f32),
    options: TextLayoutOptions,
) -> (TextLayout, TextLayout) {
    let family = FontFamily::Default;
    let one = [ShapingSpan {
        size,
        ..span(0..text.len(), &family, 400)
    }];
    let two = [
        ShapingSpan {
            size,
            ..span(0..split, &family, 400)
        },
        ShapingSpan {
            size,
            ..span(split..text.len(), &family, 400)
        },
    ];
    let fast = layout_spans(resolver, text, &one, (paragraph, lengths), widths, options);
    let slow = layout_spans(resolver, text, &two, (paragraph, lengths), widths, options);
    assert_eq!(fast.glyph_runs(0).count(), 1, "expected 1 run for {text:?}");
    assert_eq!(
        slow.glyph_runs(0).count(),
        2,
        "expected 2 runs for {text:?}"
    );
    (fast, slow)
}

#[test]
fn overflowing_unwrapped_clip_and_visible_keep_single_line_parity_and_ellipses_still_ellipsize() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let text = "Overflowing single line label";
    let split = "Overflowing ".len();
    let paragraph = ParagraphStyle::default();
    let lengths = ParagraphLengths::default();

    for overflow in [TextOverflow::Clip, TextOverflow::Visible] {
        for max_lines in [1, 3] {
            let options = TextLayoutOptions {
                overflow,
                soft_wrap: false,
                max_lines,
                min_lines: 1,
            };
            let (fast, slow) = single_and_split_layouts(
                &resolver,
                text,
                split,
                (16.0, &paragraph, lengths),
                (0.0, 72.0),
                options,
            );
            assert_full_parity(&fast, &slow, text, "ascii overflowing");
            assert_eq!(fast.line_count(), 1);
            assert_eq!(fast.line_end(0), text.len());
            assert!(fast.width() > 72.0);
            assert_eq!(fast.width(), fast.clone().into_body().content_width());
            assert!(fast.did_overflow_width());
            assert!(!fast.did_overflow_height());
            assert!(!fast.is_line_ellipsized(0));
            assert!(fast.holds(0.0, 72.0));
            assert!(fast.holds(0.0, 10_000.0));
        }
    }

    for overflow in [
        TextOverflow::Ellipsis,
        TextOverflow::StartEllipsis,
        TextOverflow::MiddleEllipsis,
    ] {
        let options = TextLayoutOptions {
            overflow,
            soft_wrap: false,
            max_lines: 1,
            min_lines: 1,
        };
        let family = FontFamily::Default;
        let spans = [span(0..text.len(), &family, 400)];
        let laid = TextLayouter::default().layout(
            &LayoutInput {
                text,
                spans: &spans,
                placeholders: None,
                paragraph: &paragraph,
                lengths,
                min_width: 0.0,
                max_width: 72.0,
                options,
            },
            &resolver,
        );
        assert_eq!(laid.line_count(), 1, "{overflow:?}");
        assert!(laid.is_line_ellipsized(0), "{overflow:?}");
        assert!(laid.width() <= 72.0, "{overflow:?}: {}", laid.width());
        assert!(
            laid.line_right(0) <= 72.0,
            "{overflow:?}: {}",
            laid.line_right(0)
        );
        assert!(laid.into_body().content_width() > 72.0, "{overflow:?}");
    }
}

#[test]
fn overflowing_unwrapped_rtl_single_line_matches_slow_path_and_hit_tests() {
    let resolver = FontFamilyResolver::new([typeface(ARABIC_VF)]);
    let text = "مرحبا بالعالم الطويل جدا";
    let paragraph_ltr_space = ParagraphStyle {
        text_direction: TextDirection::Content,
        text_align: TextAlign::Start,
        ..ParagraphStyle::default()
    };
    let lengths = ParagraphLengths::default();

    for align in [TextAlign::Start, TextAlign::Center, TextAlign::End] {
        let paragraph = ParagraphStyle {
            text_align: align,
            ..paragraph_ltr_space
        };
        for overflow in [TextOverflow::Clip, TextOverflow::Visible] {
            let options = TextLayoutOptions {
                overflow,
                soft_wrap: false,
                max_lines: 1,
                min_lines: 1,
            };
            let family = FontFamily::Default;
            let single_spans = [span(0..text.len(), &family, 400)];
            let spaced = format!("{text} ");
            let spaced_spans = [span(0..spaced.len(), &family, 400)];

            let mut layouter = TextLayouter::default();
            let fast = layouter.layout(
                &LayoutInput {
                    text,
                    spans: &single_spans,
                    placeholders: None,
                    paragraph: &paragraph,
                    lengths,
                    min_width: 0.0,
                    max_width: 64.0,
                    options,
                },
                &resolver,
            );
            let slow = layouter.layout(
                &LayoutInput {
                    text: &spaced,
                    spans: &spaced_spans,
                    placeholders: None,
                    paragraph: &paragraph,
                    lengths,
                    min_width: 0.0,
                    max_width: 64.0,
                    options,
                },
                &resolver,
            );

            assert_eq!(fast.width().to_bits(), slow.width().to_bits());
            assert_eq!(
                fast.clone().into_body().content_width().to_bits(),
                slow.clone().into_body().content_width().to_bits()
            );
            assert_eq!(fast.did_overflow_width(), slow.did_overflow_width());
            assert!(fast.did_overflow_width());
            assert_eq!(fast.did_overflow_height(), slow.did_overflow_height());
            assert_eq!(fast.glyph_reach(), slow.glyph_reach());
            assert_eq!(fast.baselines(), slow.baselines());
            assert_eq!(fast.line_left(0), slow.line_left(0));
            assert_eq!(fast.line_right(0), slow.line_right(0));

            // Hit-testing on RTL runs maps right edge -> offset 0 and left edge -> text.len().
            let y = fast.line_baseline(0);
            assert_close(
                fast.horizontal_position(0, CaretDirection::Primary),
                fast.line_right(0),
                "rtl start caret",
            );
            assert_close(
                fast.horizontal_position(text.len(), CaretDirection::Primary),
                fast.line_left(0),
                "rtl end caret",
            );
            assert_eq!(fast.offset_for_position(fast.line_right(0) + 10.0, y), 0);
            assert_eq!(
                fast.offset_for_position(fast.line_left(0) - 10.0, y),
                text.len()
            );
        }
    }
}

#[test]
fn fallback_font_single_line_uses_fallback_extent_and_matches_slow_path() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(DEVANAGARI_VF)]);
    let devanagari_only = FontFamilyResolver::new([typeface(DEVANAGARI_VF)]);
    let latin_only = FontFamilyResolver::new([typeface(ROBOTO)]);
    // Keep pure Devanagari text so Roboto is not pulled in for ASCII spaces,
    // exercising the single-face (`faces.len() == 1`) fallback fast path.
    let text = "नमस्तेनमस्तेनमस्ते";
    let split = "नमस्ते".len();
    let paragraph = ParagraphStyle::default();
    let lengths = ParagraphLengths::default();
    let options = TextLayoutOptions {
        overflow: TextOverflow::Clip,
        soft_wrap: false,
        max_lines: 1,
        min_lines: 1,
    };

    let (fallback, slow) = single_and_split_layouts(
        &resolver,
        text,
        split,
        (16.0, &paragraph, lengths),
        (0.0, 48.0),
        options,
    );
    let family = FontFamily::Default;
    let spans = [span(0..text.len(), &family, 400)];
    let input = LayoutInput {
        text,
        spans: &spans,
        placeholders: None,
        paragraph: &paragraph,
        lengths,
        min_width: 0.0,
        max_width: 48.0,
        options,
    };
    let mut layouter = TextLayouter::default();
    let direct_fallback = layouter.layout(&input, &devanagari_only);
    let latin = layouter.layout(
        &LayoutInput {
            text: "hello",
            spans: &[span(0..5, &family, 400)],
            ..input
        },
        &latin_only,
    );

    assert!(fallback.height() > latin.height());
    assert_eq!(
        fallback.height().to_bits(),
        direct_fallback.height().to_bits()
    );
    assert_eq!(fallback.baselines(), direct_fallback.baselines());
    assert_eq!(fallback.glyph_reach(), direct_fallback.glyph_reach());
    assert_eq!(
        fallback.width().to_bits(),
        direct_fallback.width().to_bits()
    );
    assert_full_parity(&fallback, &slow, text, "fallback font");
    assert!(fallback.did_overflow_width());
}

#[test]
fn min_lines_grid_rounding_and_wide_glyph_reach_match_slow_path() {
    let resolver = FontFamilyResolver::new([typeface(TEST_WIDE)]);
    let text = "AB CD";
    let split = "AB ".len();

    for grid in [1.0, 1.24, 2.0, 2.625] {
        for min_height in [0.0, 18.0, 55.3] {
            let paragraph = ParagraphStyle {
                line_height: TextUnit::Sp(14.0),
                line_height_style: Some(LineHeightStyle {
                    mode: LineHeightMode::Tight,
                    ..LineHeightStyle::default()
                }),
                ..ParagraphStyle::default()
            };
            let lengths = ParagraphLengths {
                line_height: Some(14.0),
                min_height,
                grid,
                ..ParagraphLengths::default()
            };
            let options = TextLayoutOptions {
                overflow: TextOverflow::Clip,
                soft_wrap: false,
                max_lines: 1,
                min_lines: 3,
            };
            let (fast, slow) = single_and_split_layouts(
                &resolver,
                text,
                split,
                (16.0, &paragraph, lengths),
                (0.0, 12.0),
                options,
            );
            assert_full_parity(&fast, &slow, text, "min_height and TEST_WIDE");
        }
    }
}

#[test]
fn alternating_line_boxes_and_layout_into_reuse_match_fresh_layouts() {
    let resolver = FontFamilyResolver::new([typeface(TEST_MONO)]);
    let family = FontFamily::Default;
    let paragraph = ParagraphStyle::default();
    let options = TextLayoutOptions {
        overflow: TextOverflow::Clip,
        soft_wrap: false,
        max_lines: 1,
        min_lines: 1,
    };

    let mut reused_layouter = TextLayouter::default();
    let mut recycled = TextLayout::default();
    for (idx, (text, size, grid)) in [
        ("00001", 12.0, 2.0),
        ("420", 10.4, 2.0),
        ("00002", 12.0, 2.0),
        ("888", 10.4, 2.0),
        ("line 1\nline 2", 12.0, 2.0),
        ("00003", 12.0, 2.0),
        ("999", 10.4, 2.0),
    ]
    .into_iter()
    .enumerate()
    {
        let spans = [ShapingSpan {
            size,
            ..span(0..text.len(), &family, 400)
        }];
        let input = LayoutInput {
            text,
            spans: &spans,
            placeholders: None,
            paragraph: &paragraph,
            lengths: ParagraphLengths {
                grid,
                ..ParagraphLengths::default()
            },
            min_width: 0.0,
            max_width: 24.0,
            options,
        };
        let fresh = TextLayouter::default().layout(&input, &resolver);
        let laid = reused_layouter.layout(&input, &resolver);
        reused_layouter.layout_into(&input, &resolver, &mut recycled);

        assert_eq!(laid.height(), fresh.height(), "case {idx}");
        assert_eq!(laid.baselines(), fresh.baselines(), "case {idx}");
        assert_eq!(laid.width(), fresh.width(), "case {idx}");
        assert_eq!(
            laid.did_overflow_width(),
            fresh.did_overflow_width(),
            "case {idx}"
        );
        assert_eq!(recycled.height(), fresh.height(), "recycled case {idx}");
        assert_eq!(
            recycled.baselines(),
            fresh.baselines(),
            "recycled case {idx}"
        );
        assert_eq!(recycled.width(), fresh.width(), "recycled case {idx}");
        assert_eq!(
            recycled.glyph_reach(),
            fresh.glyph_reach(),
            "recycled case {idx}"
        );
    }
}

#[test]
fn ltr_alignments_and_first_line_indent_keep_slow_path_parity() {
    let mono = FontFamilyResolver::new([typeface(TEST_MONO)]);
    let text = "Hello World";
    let split = "Hello ".len();
    let lengths = ParagraphLengths::default();

    for align in [
        TextAlign::Start,
        TextAlign::Center,
        TextAlign::End,
        TextAlign::Left,
        TextAlign::Right,
        TextAlign::Justify,
    ] {
        let paragraph = ParagraphStyle {
            text_align: align,
            ..ParagraphStyle::default()
        };
        for max_width in [24.0, 160.0] {
            for overflow in [TextOverflow::Clip, TextOverflow::Visible] {
                let options = TextLayoutOptions {
                    overflow,
                    soft_wrap: false,
                    max_lines: 1,
                    min_lines: 1,
                };
                let (fast, slow) = single_and_split_layouts(
                    &mono,
                    text,
                    split,
                    (10.0, &paragraph, lengths),
                    (0.0, max_width),
                    options,
                );
                assert_full_parity(&fast, &slow, text, "ltr alignment");
            }
        }
    }

    let indented = ParagraphLengths {
        first_line_indent: 14.0,
        ..ParagraphLengths::default()
    };
    let paragraph = ParagraphStyle::default();
    let options = TextLayoutOptions {
        overflow: TextOverflow::Clip,
        soft_wrap: false,
        max_lines: 1,
        min_lines: 1,
    };
    let (fast, slow) = single_and_split_layouts(
        &mono,
        text,
        split,
        (10.0, &paragraph, indented),
        (0.0, 48.0),
        options,
    );
    assert_full_parity(&fast, &slow, text, "first_line_indent");
}

#[test]
fn letter_spacing_and_baseline_shift_keep_slow_path_parity() {
    let mono = FontFamilyResolver::new([typeface(TEST_MONO)]);
    let text = "Hello World";
    let split = "Hello ".len();
    let family = FontFamily::Default;
    let paragraph = ParagraphStyle::default();
    let lengths = ParagraphLengths::default();
    let options = TextLayoutOptions {
        overflow: TextOverflow::Clip,
        soft_wrap: false,
        max_lines: 1,
        min_lines: 1,
    };

    for (letter_spacing, baseline_shift, label) in [
        (Some(2.0), 0.0, "positive letter_spacing"),
        (Some(-2.0), 0.0, "negative letter_spacing"),
        (None, 4.0, "positive baseline_shift"),
        (None, -3.0, "negative baseline_shift"),
    ] {
        let one = [ShapingSpan {
            size: 10.0,
            letter_spacing,
            baseline_shift,
            ..span(0..text.len(), &family, 400)
        }];
        let two = [
            ShapingSpan {
                size: 10.0,
                letter_spacing,
                baseline_shift,
                ..span(0..split, &family, 400)
            },
            ShapingSpan {
                size: 10.0,
                letter_spacing,
                baseline_shift,
                ..span(split..text.len(), &family, 400)
            },
        ];
        let single = layout_spans(
            &mono,
            text,
            &one,
            (&paragraph, lengths),
            (0.0, 48.0),
            options,
        );
        let split_layout = layout_spans(
            &mono,
            text,
            &two,
            (&paragraph, lengths),
            (0.0, 48.0),
            options,
        );
        assert_full_parity(&single, &split_layout, text, label);
    }
}

#[test]
fn mixed_paragraph_and_run_bidi_keep_slow_path_parity() {
    let mono = FontFamilyResolver::new([typeface(TEST_MONO)]);
    let text = "Hello World";
    let split = "Hello ".len();
    let family = FontFamily::Default;
    let lengths = ParagraphLengths::default();
    let options = TextLayoutOptions {
        overflow: TextOverflow::Clip,
        soft_wrap: false,
        max_lines: 1,
        min_lines: 1,
    };

    let rtl_paragraph = ParagraphStyle {
        text_direction: TextDirection::Rtl,
        text_align: TextAlign::Start,
        ..ParagraphStyle::default()
    };
    let (rtl_latin_fast, rtl_latin_slow) = single_and_split_layouts(
        &mono,
        text,
        split,
        (10.0, &rtl_paragraph, lengths),
        (0.0, 140.0),
        options,
    );
    assert_full_parity(&rtl_latin_fast, &rtl_latin_slow, text, "rtl para ltr run");

    let arabic = FontFamilyResolver::new([typeface(ARABIC_VF)]);
    let ar_text = "مرحبا بالعالم";
    let ar_spaced = format!("{ar_text} ");
    let ltr_paragraph = ParagraphStyle {
        text_direction: TextDirection::Ltr,
        text_align: TextAlign::Start,
        ..ParagraphStyle::default()
    };
    let ar_one = [span(0..ar_text.len(), &family, 400)];
    let ar_ref = [span(0..ar_spaced.len(), &family, 400)];
    let mut layouter = TextLayouter::default();
    let fast_ar = layouter.layout(
        &LayoutInput {
            text: ar_text,
            spans: &ar_one,
            placeholders: None,
            paragraph: &ltr_paragraph,
            lengths,
            min_width: 0.0,
            max_width: 140.0,
            options,
        },
        &arabic,
    );
    let slow_ar = layouter.layout(
        &LayoutInput {
            text: &ar_spaced,
            spans: &ar_ref,
            placeholders: None,
            paragraph: &ltr_paragraph,
            lengths,
            min_width: 0.0,
            max_width: 140.0,
            options,
        },
        &arabic,
    );
    assert_eq!(fast_ar.width().to_bits(), slow_ar.width().to_bits());
    assert_eq!(fast_ar.height().to_bits(), slow_ar.height().to_bits());
    assert_eq!(fast_ar.line_left(0), slow_ar.line_left(0));
    assert_eq!(fast_ar.line_right(0), slow_ar.line_right(0));
    assert_eq!(fast_ar.baselines(), slow_ar.baselines());
}

#[test]
fn relayout_on_single_line_fast_path_matches_fresh_layout() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let text = "Overflowing single line label";
    let family = FontFamily::Default;
    let spans = [span(0..text.len(), &family, 400)];
    let paragraph = ParagraphStyle::default();
    let lengths = ParagraphLengths::default();
    let options = TextLayoutOptions {
        overflow: TextOverflow::Clip,
        soft_wrap: false,
        max_lines: 1,
        min_lines: 1,
    };
    let wide = LayoutInput {
        text,
        spans: &spans,
        placeholders: None,
        paragraph: &paragraph,
        lengths,
        min_width: 0.0,
        max_width: 400.0,
        options,
    };
    let narrow = LayoutInput {
        max_width: 72.0,
        ..wide.clone()
    };
    let mut layouter = TextLayouter::default();
    let shaped = layouter.layout(&wide, &resolver);
    let relaid = layouter.relayout(&narrow, &resolver, &shaped);
    let fresh = TextLayouter::default().layout(&narrow, &resolver);
    assert_full_parity(&relaid, &fresh, text, "relayout single line");
}

#[cfg(feature = "whole-advances")]
#[test]
fn whole_advances_single_line_matches_slow_path() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let text = "Overflowing single line label";
    let split = "Overflowing ".len();
    let paragraph = ParagraphStyle::default();
    for advances in [
        cranpose_text::AdvanceRounding::Glyphs,
        cranpose_text::AdvanceRounding::GlyphsAndSpacing,
    ] {
        let lengths = ParagraphLengths {
            grid: 2.0,
            advances,
            ..ParagraphLengths::default()
        };
        for max_width in [72.0, 400.0] {
            let options = TextLayoutOptions {
                overflow: TextOverflow::Clip,
                soft_wrap: false,
                max_lines: 1,
                min_lines: 1,
            };
            let (fast, slow) = single_and_split_layouts(
                &resolver,
                text,
                split,
                (16.0, &paragraph, lengths),
                (0.0, max_width),
                options,
            );
            assert_full_parity(&fast, &slow, text, "whole-advances");
        }
    }
}
