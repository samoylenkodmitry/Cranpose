use cranpose_text::{
    AdvanceRounding, FontFamily, FontFamilyResolver, FontRequest, FontStyle, FontWeight,
    LayoutInput, LineHeightMode, LineHeightStyle, LineHeightTrim, ParagraphLengths, ParagraphStyle,
    PlatformParagraphStyle, ShortPlainAsciiRequest, TextAlign, TextDirection, TextLayout,
    TextLayoutOptions, TextLayouter, TextOverflow, TextUnit, Typeface,
};

use crate::fonts::{
    DEJAVU, NOTO_SANS_MERGED, ROBOTO, TEST_KERN_TABLE, TEST_KERNS, TEST_MONO, TEST_SPACE_KERNS,
    TEST_SUBSTITUTIONS, TEST_WIDE, bytes, plain_input, span, typeface,
};

fn tracked_noto() -> Typeface {
    let font = bytes(NOTO_SANS_MERGED);
    let tracking = bytes("crates/cranpose-text/tests/fixtures/default_tracking.trak");
    let tables = u16::from_be_bytes([font[4], font[5]]);
    let directory_end = 12 + usize::from(tables) * 16;
    let mut tracked = font[..directory_end].to_vec();
    tracked[4..6].copy_from_slice(&(tables + 1).to_be_bytes());
    for record in tracked[12..].as_chunks_mut::<16>().0 {
        let offset = u32::from_be_bytes([record[8], record[9], record[10], record[11]]);
        record[8..12].copy_from_slice(&(offset + 16).to_be_bytes());
    }
    let length = |count: usize| u32::try_from(count).expect("the font is small");
    tracked.extend_from_slice(b"trak");
    tracked.extend_from_slice(&0u32.to_be_bytes());
    tracked.extend_from_slice(&length(font.len() + 16).to_be_bytes());
    tracked.extend_from_slice(&length(tracking.len()).to_be_bytes());
    tracked.extend_from_slice(&font[directory_end..]);
    tracked.extend_from_slice(&tracking);
    Typeface::from_bytes(tracked).expect("the tracked font reads")
}

fn full_layout(
    layouter: &mut TextLayouter,
    resolver: &FontFamilyResolver,
    req: &ShortPlainAsciiRequest<'_>,
) -> TextLayout {
    let mut primary = span(0..req.text.len(), req.font.family, req.font.weight.value());
    primary.font.style = req.font.style;
    primary.size = req.size;
    let spans = [primary];
    let input = LayoutInput {
        paragraph: req.paragraph,
        lengths: ParagraphLengths {
            line_height: req.line_height,
            grid: req.grid,
            advances: req.advances,
            ..ParagraphLengths::default()
        },
        min_width: req.min_width,
        max_width: req.max_width,
        options: req.options,
        ..plain_input(req.text, &spans)
    };
    layouter.layout(&input, resolver)
}

fn assert_layouts_identical(label: &str, fast: &TextLayout, full: &TextLayout) {
    assert_eq!(fast, full, "{label}: TextLayout equality mismatch");
    assert_eq!(
        fast.width().to_bits(),
        full.width().to_bits(),
        "{label}: width bits mismatch"
    );
    assert_eq!(
        fast.height().to_bits(),
        full.height().to_bits(),
        "{label}: height bits mismatch"
    );
    assert_eq!(
        fast.line_count(),
        full.line_count(),
        "{label}: line_count mismatch"
    );
    assert_eq!(
        fast.did_overflow_width(),
        full.did_overflow_width(),
        "{label}: did_overflow_width mismatch"
    );
    assert_eq!(
        fast.did_overflow_height(),
        full.did_overflow_height(),
        "{label}: did_overflow_height mismatch"
    );
    assert_eq!(
        fast.glyph_reach(),
        full.glyph_reach(),
        "{label}: glyph_reach mismatch"
    );
    assert_eq!(
        fast.line_baseline(0).to_bits(),
        full.line_baseline(0).to_bits(),
        "{label}: line_baseline(0) mismatch"
    );
    assert_eq!(
        fast.max_widths_kept(0.0),
        full.max_widths_kept(0.0),
        "{label}: max_widths_kept mismatch"
    );
    for probe in [0.0, 20.0, 80.0, 200.0, f32::INFINITY] {
        assert_eq!(
            fast.holds(0.0, probe),
            full.holds(0.0, probe),
            "{label}: holds(0.0, {probe}) mismatch"
        );
    }
    for line in 0..full.line_count() {
        let fast_glyphs: Vec<_> = fast
            .glyph_runs(line)
            .flat_map(|run| run.positions().collect::<Vec<_>>())
            .collect();
        let full_glyphs: Vec<_> = full
            .glyph_runs(line)
            .flat_map(|run| run.positions().collect::<Vec<_>>())
            .collect();
        assert_eq!(fast_glyphs, full_glyphs, "{label}: glyphs on line {line}");
    }
}

fn default_request<'a>(text: &'a str, paragraph: &'a ParagraphStyle) -> ShortPlainAsciiRequest<'a> {
    ShortPlainAsciiRequest {
        text,
        font: FontRequest {
            family: &FontFamily::Default,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        },
        size: 14.0,
        paragraph,
        line_height: None,
        grid: 1.0,
        advances: AdvanceRounding::None,
        min_width: 0.0,
        max_width: f32::INFINITY,
        options: TextLayoutOptions::default(),
    }
}

#[test]
fn short_plain_ascii_matches_full_layout_across_fonts_and_strings() {
    let fonts = [
        ("roboto", ROBOTO),
        ("dejavu", DEJAVU),
        ("noto", NOTO_SANS_MERGED),
        ("test_mono", TEST_MONO),
        ("test_kerns", TEST_KERNS),
        ("test_space_kerns", TEST_SPACE_KERNS),
        ("test_substitutions", TEST_SUBSTITUTIONS),
        ("test_wide", TEST_WIDE),
    ];
    let samples = [
        "0", "42", "00000", "58695", "999", "A", "Tile", "AV", "To", "Wa", "A B", "1 23", "$9.99",
        "#1-a", "fi",
    ];
    let paragraph = ParagraphStyle::default();
    let mut fast_layouter = TextLayouter::default();
    let mut full_layouter = TextLayouter::default();

    for (font_name, path) in fonts {
        let resolver = FontFamilyResolver::new([typeface(path)]);
        for sample in samples {
            let req = default_request(sample, &paragraph);
            let full = full_layout(&mut full_layouter, &resolver, &req);
            if let Some(fast) = fast_layouter.try_layout_short_plain_ascii(&req, &resolver) {
                assert_layouts_identical(&format!("{font_name}:{sample:?}"), &fast, &full);
            } else {
                // Fonts without `PlainGlyphs` (e.g. `dejavu` with a `kern` table),
                // ligature pairs ("fi"), or synthetic glyph subsets may fall back.
                assert!(
                    sample == "fi"
                        || matches!(
                            font_name,
                            "dejavu"
                                | "test_substitutions"
                                | "test_space_kerns"
                                | "test_wide"
                                | "test_kerns"
                        ),
                    "{font_name}:{sample:?} unexpectedly bypassed short ASCII path"
                );
            }
        }
    }
}

#[test]
fn short_plain_ascii_matches_alignments_line_heights_overflows_and_synthesis() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(TEST_MONO)]);
    let mut fast_layouter = TextLayouter::default();
    let mut full_layouter = TextLayouter::default();

    // Tight line height that triggers `InkReach::Lines` band-past computation.
    let tight_paragraph = ParagraphStyle {
        line_height: TextUnit::Sp(8.0),
        line_height_style: Some(LineHeightStyle {
            mode: LineHeightMode::Tight,
            trim: LineHeightTrim::Both,
            ..LineHeightStyle::default()
        }),
        ..ParagraphStyle::default()
    };
    let padded_paragraph = ParagraphStyle {
        line_height: TextUnit::Em(1.4),
        platform_style: Some(PlatformParagraphStyle {
            include_font_padding: Some(true),
            shaping: None,
        }),
        ..ParagraphStyle::default()
    };

    for align in [
        TextAlign::Unspecified,
        TextAlign::Start,
        TextAlign::Left,
        TextAlign::Center,
        TextAlign::Right,
        TextAlign::End,
        TextAlign::Justify,
    ] {
        for (name, base_paragraph, line_height, size, grid) in [
            ("default", ParagraphStyle::default(), None, 11.0, 1.0),
            ("tight_ink", tight_paragraph.clone(), Some(8.0), 16.0, 2.0),
            (
                "padded_em",
                padded_paragraph.clone(),
                Some(14.0 * 1.4),
                14.0,
                1.5,
            ),
        ] {
            let paragraph = ParagraphStyle {
                text_align: align,
                ..base_paragraph
            };
            let req = ShortPlainAsciiRequest {
                text: "00042",
                font: FontRequest {
                    family: &FontFamily::Default,
                    weight: FontWeight::BOLD,
                    style: FontStyle::Italic,
                },
                size,
                paragraph: &paragraph,
                line_height,
                grid,
                advances: AdvanceRounding::None,
                min_width: 80.0,
                max_width: 120.0,
                options: TextLayoutOptions {
                    soft_wrap: true,
                    max_lines: 1,
                    overflow: TextOverflow::Ellipsis,
                    ..TextLayoutOptions::default()
                },
            };
            let fast = fast_layouter
                .try_layout_short_plain_ascii(&req, &resolver)
                .expect("fitting aligned short ASCII must take fast path");
            let full = full_layout(&mut full_layouter, &resolver, &req);
            assert_layouts_identical(&format!("{name}:{align:?}"), &fast, &full);
        }
    }
}

#[test]
fn short_plain_ascii_rejects_ineligible_inputs_and_preserves_target_on_into() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let mut layouter = TextLayouter::default();
    let paragraph = ParagraphStyle::default();

    for rejected in ["", "1234567", "abc ", " ", "a\nb", "caf\u{e9}"] {
        let req = default_request(rejected, &paragraph);
        assert!(
            layouter
                .try_layout_short_plain_ascii(&req, &resolver)
                .is_none(),
            "ineligible input {rejected:?} must fall back"
        );
    }

    // RTL and ContentOrRtl without Latin letters must fall back; ContentOrRtl
    // with a Latin letter stays LTR and matches full layout.
    let rtl_paragraph = ParagraphStyle {
        text_direction: TextDirection::Rtl,
        ..ParagraphStyle::default()
    };
    assert!(
        layouter
            .try_layout_short_plain_ascii(&default_request("abc", &rtl_paragraph), &resolver)
            .is_none(),
        "RTL direction must fall back"
    );
    let content_rtl = ParagraphStyle {
        text_direction: TextDirection::ContentOrRtl,
        ..ParagraphStyle::default()
    };
    assert!(
        layouter
            .try_layout_short_plain_ascii(&default_request("00000", &content_rtl), &resolver)
            .is_none(),
        "ContentOrRtl with digits only must fall back"
    );
    let ltr_in_content_rtl = default_request("A12", &content_rtl);
    let fast_ltr = layouter
        .try_layout_short_plain_ascii(&ltr_in_content_rtl, &resolver)
        .expect("ContentOrRtl with Latin letter resolves LTR");
    let full_ltr = full_layout(&mut TextLayouter::default(), &resolver, &ltr_in_content_rtl);
    assert_layouts_identical("content_or_rtl_latin", &fast_ltr, &full_ltr);

    // Overflowing soft-wrap and ellipsis must fall back without mutating `layout`.
    let seed = layouter
        .try_layout_short_plain_ascii(&default_request("OK", &paragraph), &resolver)
        .expect("seed layout succeeds");
    let mut target = seed.clone();
    let narrow_wrap = ShortPlainAsciiRequest {
        max_width: 5.0,
        options: TextLayoutOptions {
            soft_wrap: true,
            ..TextLayoutOptions::default()
        },
        ..default_request("123456", &paragraph)
    };
    assert!(
        !layouter.try_layout_short_plain_ascii_into(&narrow_wrap, &resolver, &mut target),
        "overflowing soft-wrap must fall back"
    );
    assert_eq!(target, seed, "failed _into must leave target untouched");

    let narrow_ellipsis = ShortPlainAsciiRequest {
        max_width: 5.0,
        options: TextLayoutOptions {
            soft_wrap: false,
            max_lines: 1,
            overflow: TextOverflow::Ellipsis,
            ..TextLayoutOptions::default()
        },
        ..default_request("123456", &paragraph)
    };
    assert!(
        !layouter.try_layout_short_plain_ascii_into(&narrow_ellipsis, &resolver, &mut target),
        "overflowing ellipsis must fall back"
    );
    assert_eq!(
        target, seed,
        "failed ellipsis _into must leave target untouched"
    );

    // Tracked font and TrueType kern-table font must bypass cleanly.
    let tracked_resolver = FontFamilyResolver::new([tracked_noto()]);
    assert!(
        layouter
            .try_layout_short_plain_ascii(&default_request("123", &paragraph), &tracked_resolver)
            .is_none(),
        "font with non-zero trak table must bypass short ASCII path"
    );
    let kern_table_resolver = FontFamilyResolver::new([typeface(TEST_KERN_TABLE)]);
    assert!(
        layouter
            .try_layout_short_plain_ascii(&default_request("AV", &paragraph), &kern_table_resolver)
            .is_none(),
        "font with TrueType kern table must bypass short ASCII path"
    );
}

#[test]
fn a_scene_in_flight_leaves_a_layout_for_the_next_label() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let paragraph = ParagraphStyle::default();
    let mut layouter = TextLayouter::default();
    let mut retired = cranpose_text::Retired::new(2);
    let [old, first, second] = ["0", "11", "22"].map(|label| {
        full_layout(
            &mut layouter,
            &resolver,
            &default_request(label, &paragraph),
        )
    });
    retired.retire_layout(old.into_body());
    // The scene still displays both labels while the next frame lays out.
    for label in [&first, &second] {
        retired.retire_layout(label.clone().into_body());
    }
    let spare = retired
        .free_layout()
        .expect("the next frame can reuse a layout");
    let mut next = TextLayout::from_owned_body(spare);
    let request = default_request("333", &paragraph);
    assert!(layouter.try_layout_short_plain_ascii_into(&request, &resolver, &mut next));
    for (layout, text) in [(&first, "11"), (&second, "22"), (&next, "333")] {
        let expected = full_layout(&mut layouter, &resolver, &default_request(text, &paragraph));
        assert_layouts_identical(text, layout, &expected);
    }

    let mut behind_scene = cranpose_text::Retired::new(3);
    for label in [&first, &second] {
        behind_scene.retire_layout(label.clone().into_body());
    }
    behind_scene.retire_layout(next.into_body());
    let available = behind_scene
        .free_layout()
        .expect("a free label follows the two on screen");
    let expected = full_layout(&mut layouter, &resolver, &request);
    assert_layouts_identical(
        "333",
        &available.to_exact_layout(expected.width()),
        &expected,
    );
}

#[test]
fn short_plain_ascii_into_reuses_body_and_handles_resolver_switches() {
    let resolver_a = FontFamilyResolver::new([typeface(ROBOTO)]);
    let resolver_b = FontFamilyResolver::new([typeface(TEST_MONO)]);
    let paragraph = ParagraphStyle::default();
    let mut layouter = TextLayouter::default();
    let mut oracle = TextLayouter::default();

    // Start from a multi-line layout (`Small`) and refill into a short ASCII layout.
    let long_spans = [span(0..40, &FontFamily::Default, 400)];
    let long_input = LayoutInput {
        max_width: 40.0,
        options: TextLayoutOptions {
            soft_wrap: true,
            ..TextLayoutOptions::default()
        },
        ..plain_input("word one word two word three word four!!", &long_spans)
    };
    let mut recycled = layouter.layout(&long_input, &resolver_a);
    assert!(
        recycled.line_count() > 1,
        "seed layout should start multi-line"
    );

    let req_a = default_request("12345", &paragraph);
    assert!(
        layouter.try_layout_short_plain_ascii_into(&req_a, &resolver_a, &mut recycled),
        "short ASCII _into should refill retired multi-line layout"
    );
    let full_a = full_layout(&mut oracle, &resolver_a, &req_a);
    assert_layouts_identical("recycled_from_multiline", &recycled, &full_a);

    // Switching resolvers WITHOUT `forget_faces` must resolve the new font.
    let req_b = default_request("12345", &paragraph);
    let shared_clone = recycled.clone();
    assert!(
        layouter.try_layout_short_plain_ascii_into(&req_b, &resolver_b, &mut recycled),
        "short ASCII _into should allocate a fresh body when shared"
    );
    let full_b = full_layout(&mut oracle, &resolver_b, &req_b);
    assert_layouts_identical("switched_resolver", &recycled, &full_b);
    assert_layouts_identical("previous_clone_preserved", &shared_clone, &full_a);

    // After `forget_faces`, subsequent calls rebuild shaper plan cleanly.
    layouter.forget_faces();
    let after_forget = layouter
        .try_layout_short_plain_ascii(&req_a, &resolver_a)
        .expect("short ASCII recovers after forget_faces");
    assert_layouts_identical("after_forget_faces", &after_forget, &full_a);
}

#[cfg(feature = "whole-advances")]
#[test]
fn short_plain_ascii_matches_whole_advances_rounding() {
    let fonts = [ROBOTO, TEST_KERNS, TEST_SPACE_KERNS];
    let paragraph = ParagraphStyle::default();
    let mut fast_layouter = TextLayouter::default();
    let mut full_layouter = TextLayouter::default();

    for path in fonts {
        let resolver = FontFamilyResolver::new([typeface(path)]);
        for advances in [AdvanceRounding::Glyphs, AdvanceRounding::GlyphsAndSpacing] {
            for grid in [1.0, 2.0, 2.625, 3.0] {
                for sample in ["00000", "AV", "To", "A V", "1 2 3"] {
                    let req = ShortPlainAsciiRequest {
                        grid,
                        advances,
                        ..default_request(sample, &paragraph)
                    };
                    let full = full_layout(&mut full_layouter, &resolver, &req);
                    if let Some(fast) = fast_layouter.try_layout_short_plain_ascii(&req, &resolver)
                    {
                        assert_layouts_identical(
                            &format!("{path}:{advances:?}:g{grid}:{sample:?}"),
                            &fast,
                            &full,
                        );
                    } else {
                        assert!(
                            path != ROBOTO,
                            "Roboto whole-advances {advances:?}:g{grid}:{sample:?} must take fast path"
                        );
                    }
                }
            }
        }
    }
}
