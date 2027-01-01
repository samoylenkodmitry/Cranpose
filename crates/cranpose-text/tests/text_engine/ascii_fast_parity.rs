use cranpose_text::{
    FontFamily, FontFamilyResolver, FontFeature, FontStyle, LayoutInput, LineHeightMode,
    LineHeightStyle, LineHeightTrim, ParagraphLengths, ParagraphStyle, TextAlign, TextDirection,
    TextLayout, TextLayoutOptions, TextLayouter, TextOverflow, Typeface, font_feature_settings,
};

use crate::fonts::{
    DEJAVU, NOTO_SANS_MERGED, ROBOTO, TEST_KERN_TABLE, TEST_KERNS, TEST_MONO, TEST_SPACE_KERNS,
    TEST_SUBSTITUTIONS, TEST_WIDE, bytes, plain_input, span, typeface,
};

#[derive(Clone)]
struct CaseOptions<'a> {
    text: &'a str,
    size: f32,
    weight: u16,
    style: FontStyle,
    letter_spacing: Option<f32>,
    baseline_shift: f32,
    paragraph: ParagraphStyle,
    lengths: ParagraphLengths,
    min_width: f32,
    max_width: f32,
    options: TextLayoutOptions,
}

impl Default for CaseOptions<'static> {
    fn default() -> Self {
        Self {
            text: "Hello World",
            size: 16.0,
            weight: 400,
            style: FontStyle::Normal,
            letter_spacing: None,
            baseline_shift: 0.0,
            paragraph: ParagraphStyle::default(),
            lengths: ParagraphLengths::default(),
            min_width: 0.0,
            max_width: f32::INFINITY,
            options: TextLayoutOptions::default(),
        }
    }
}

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
    let length = |bytes: usize| u32::try_from(bytes).expect("the font is small");
    tracked.extend_from_slice(b"trak");
    tracked.extend_from_slice(&0u32.to_be_bytes());
    tracked.extend_from_slice(&length(font.len() + 16).to_be_bytes());
    tracked.extend_from_slice(&length(tracking.len()).to_be_bytes());
    tracked.extend_from_slice(&font[directory_end..]);
    tracked.extend_from_slice(&tracking);
    Typeface::from_bytes(tracked).expect("the tracked font reads")
}

#[derive(Clone, Copy)]
enum ItemizerPath {
    Fast,
    General,
}

fn layout_case(
    resolver: &FontFamilyResolver,
    case: &CaseOptions<'_>,
    path: ItemizerPath,
    features: &[FontFeature],
    recycle: Option<&mut TextLayout>,
) -> TextLayout {
    let family = FontFamily::Default;
    let mut primary = span(0..case.text.len(), &family, case.weight);
    primary.font.style = case.style;
    primary.size = case.size;
    primary.letter_spacing = case.letter_spacing;
    primary.baseline_shift = case.baseline_shift;
    primary.features = features;
    let single;
    let dual;
    let spans: &[_] = match path {
        ItemizerPath::Fast => {
            single = [primary];
            &single
        }
        ItemizerPath::General => {
            let mut empty_tail = primary.clone();
            empty_tail.range = case.text.len()..case.text.len();
            dual = [primary, empty_tail];
            &dual
        }
    };
    let input = LayoutInput {
        paragraph: &case.paragraph,
        lengths: case.lengths,
        min_width: case.min_width,
        max_width: case.max_width,
        options: case.options,
        ..plain_input(case.text, spans)
    };
    let mut layouter = TextLayouter::default();
    match recycle {
        Some(target) => {
            layouter.layout_into(&input, resolver, target);
            target.clone()
        }
        None => layouter.layout(&input, resolver),
    }
}

fn relayout_case(
    resolver: &FontFamilyResolver,
    case: &CaseOptions<'_>,
    features: &[FontFeature],
    shaped: &TextLayout,
) -> TextLayout {
    let family = FontFamily::Default;
    let mut primary = span(0..case.text.len(), &family, case.weight);
    primary.font.style = case.style;
    primary.size = case.size;
    primary.letter_spacing = case.letter_spacing;
    primary.baseline_shift = case.baseline_shift;
    primary.features = features;
    let spans = [primary];
    let input = LayoutInput {
        paragraph: &case.paragraph,
        lengths: case.lengths,
        min_width: case.min_width,
        max_width: case.max_width,
        options: case.options,
        ..plain_input(case.text, &spans)
    };
    let mut layouter = TextLayouter::default();
    layouter.relayout(&input, resolver, shaped)
}

fn assert_layout_summary_identical(fast: &TextLayout, general: &TextLayout, label: &str) {
    assert_eq!(fast, general, "{label}: TextLayout mismatch");
    assert_eq!(
        fast.width().to_bits(),
        general.width().to_bits(),
        "{label}: width"
    );
    assert_eq!(
        fast.height().to_bits(),
        general.height().to_bits(),
        "{label}: height"
    );
    assert_eq!(fast.line_count(), general.line_count(), "{label}: lines");
    let (fast_first, fast_last) = fast.baselines();
    let (gen_first, gen_last) = general.baselines();
    assert_eq!(
        fast_first.to_bits(),
        gen_first.to_bits(),
        "{label}: first_baseline"
    );
    assert_eq!(
        fast_last.to_bits(),
        gen_last.to_bits(),
        "{label}: last_baseline"
    );
    assert_eq!(
        fast.did_overflow_width(),
        general.did_overflow_width(),
        "{label}: did_overflow_width"
    );
    assert_eq!(
        fast.did_overflow_height(),
        general.did_overflow_height(),
        "{label}: did_overflow_height"
    );
    assert_eq!(
        fast.glyph_reach(),
        general.glyph_reach(),
        "{label}: glyph_reach"
    );
    assert_eq!(
        fast.glyph_count(),
        general.glyph_count(),
        "{label}: glyph_count"
    );
}

fn assert_lines_and_queries_identical(
    fast: &TextLayout,
    general: &TextLayout,
    text: &str,
    label: &str,
) {
    for line in 0..fast.line_count() {
        assert_eq!(
            (
                fast.line_start(line),
                fast.line_end(line),
                fast.line_visible_end(line),
                fast.line_left(line).to_bits(),
                fast.line_right(line).to_bits(),
                fast.line_baseline(line).to_bits(),
            ),
            (
                general.line_start(line),
                general.line_end(line),
                general.line_visible_end(line),
                general.line_left(line).to_bits(),
                general.line_right(line).to_bits(),
                general.line_baseline(line).to_bits(),
            ),
            "{label}: line {line}"
        );
        let mut fast_glyphs = Vec::new();
        for run in fast.glyph_runs(line) {
            fast_glyphs.extend(run.positions());
        }
        let mut gen_glyphs = Vec::new();
        for run in general.glyph_runs(line) {
            gen_glyphs.extend(run.positions());
        }
        assert_eq!(fast_glyphs, gen_glyphs, "{label}: positioned glyphs");
    }
    for offset in 0..=text.len() {
        assert_eq!(
            fast.bounding_box(offset),
            general.bounding_box(offset),
            "{label}: bounding_box({offset})"
        );
        assert_eq!(
            fast.cursor_rect(offset),
            general.cursor_rect(offset),
            "{label}: cursor_rect({offset})"
        );
    }
    for probe in [0.0, 20.0, 60.0, 120.0, 400.0, f32::INFINITY] {
        assert_eq!(
            (fast.holds(0.0, probe), fast.holds(probe, probe)),
            (general.holds(0.0, probe), general.holds(probe, probe)),
            "{label}: holds({probe})"
        );
    }
}

fn check_case(resolver: &FontFamilyResolver, case: &CaseOptions<'_>, label: &str) {
    let fast_new = layout_case(resolver, case, ItemizerPath::Fast, &[], None);
    let general = layout_case(resolver, case, ItemizerPath::General, &[], None);
    assert_layout_summary_identical(&fast_new, &general, label);
    assert_lines_and_queries_identical(&fast_new, &general, case.text, label);

    let relaid = relayout_case(resolver, case, &[], &fast_new);
    let relaid_label = format!("{label} relayout");
    assert_layout_summary_identical(&relaid, &general, &relaid_label);
    assert_lines_and_queries_identical(&relaid, &general, case.text, &relaid_label);

    let seed = CaseOptions {
        text: "Seeded previous paragraph that wraps across lines",
        max_width: 80.0,
        ..case.clone()
    };
    let mut recycled = layout_case(resolver, &seed, ItemizerPath::Fast, &[], None);
    let fast_into = layout_case(resolver, case, ItemizerPath::Fast, &[], Some(&mut recycled));
    let into_label = format!("{label} into");
    assert_layout_summary_identical(&fast_into, &general, &into_label);
    assert_lines_and_queries_identical(&fast_into, &general, case.text, &into_label);
}

#[test]
fn ascii_fast_path_matches_kerning_and_ligatures() {
    for (path, text, label) in [
        (ROBOTO, "AVATAR To We", "roboto-kern"),
        (TEST_KERNS, "AV", "test-kerns"),
        (TEST_KERN_TABLE, "AVA To", "kern-table"),
        (TEST_SPACE_KERNS, "T A V L", "space-kerns"),
    ] {
        let resolver = FontFamilyResolver::new([typeface(path)]);
        check_case(
            &resolver,
            &CaseOptions {
                text,
                ..Default::default()
            },
            label,
        );
    }
    for path in [DEJAVU, TEST_SUBSTITUTIONS] {
        let resolver = FontFamilyResolver::new([typeface(path)]);
        for text in ["fi fl ffi", "office", "aa", "abc"] {
            check_case(
                &resolver,
                &CaseOptions {
                    text,
                    ..Default::default()
                },
                path,
            );
        }
    }
    let dejavu = FontFamilyResolver::new([typeface(DEJAVU)]);
    let no_liga: Vec<FontFeature> = font_feature_settings("liga 0").collect();
    let case = CaseOptions {
        text: "fi",
        ..Default::default()
    };
    let fast = layout_case(&dejavu, &case, ItemizerPath::Fast, &no_liga, None);
    let general = layout_case(&dejavu, &case, ItemizerPath::General, &no_liga, None);
    assert_layout_summary_identical(&fast, &general, "features-fallback");
    assert_lines_and_queries_identical(&fast, &general, "fi", "features-fallback");
}

#[test]
fn ascii_fast_path_matches_tracking_line_heights_and_ink_reach() {
    let tracked = FontFamilyResolver::new([tracked_noto()]);
    for spacing in [None, Some(0.0), Some(-0.25), Some(1.5)] {
        check_case(
            &tracked,
            &CaseOptions {
                text: "Account 1234",
                size: 10.0,
                letter_spacing: spacing,
                ..Default::default()
            },
            "tracked-noto",
        );
    }
    let roboto = FontFamilyResolver::new([typeface(ROBOTO)]);
    for (line_height, trim, mode) in [
        (None, LineHeightTrim::Both, LineHeightMode::Fixed),
        (Some(24.0), LineHeightTrim::None, LineHeightMode::Minimum),
        (
            Some(10.0),
            LineHeightTrim::FirstLineTop,
            LineHeightMode::Tight,
        ),
        (
            Some(14.0),
            LineHeightTrim::LastLineBottom,
            LineHeightMode::PerLine,
        ),
    ] {
        check_case(
            &roboto,
            &CaseOptions {
                text: "Baselines 42",
                baseline_shift: 2.0,
                paragraph: ParagraphStyle {
                    line_height_style: Some(LineHeightStyle {
                        trim,
                        mode,
                        ..LineHeightStyle::default()
                    }),
                    ..ParagraphStyle::default()
                },
                lengths: ParagraphLengths {
                    line_height,
                    min_height: 30.0,
                    grid: 2.5,
                    ..ParagraphLengths::default()
                },
                ..Default::default()
            },
            "line-height-baseline",
        );
    }
    let wide = FontFamilyResolver::new([typeface(TEST_WIDE)]);
    check_case(
        &wide,
        &CaseOptions {
            text: "Wide Ink",
            lengths: ParagraphLengths {
                line_height: Some(8.0),
                ..ParagraphLengths::default()
            },
            ..Default::default()
        },
        "ink-reach-wide",
    );
    check_case(
        &roboto,
        &CaseOptions {
            text: "Tight-Line",
            letter_spacing: Some(-1.0),
            lengths: ParagraphLengths {
                line_height: Some(8.0),
                ..ParagraphLengths::default()
            },
            ..Default::default()
        },
        "ink-reach-negative-spacing",
    );
}

#[test]
fn ascii_fast_path_matches_alignment_overflow_indent_and_directions() {
    let roboto = FontFamilyResolver::new([typeface(ROBOTO)]);
    for align in [
        TextAlign::Unspecified,
        TextAlign::Left,
        TextAlign::Right,
        TextAlign::Center,
        TextAlign::Start,
        TextAlign::End,
        TextAlign::Justify,
    ] {
        check_case(
            &roboto,
            &CaseOptions {
                text: "Aligned 123",
                paragraph: ParagraphStyle {
                    text_align: align,
                    ..ParagraphStyle::default()
                },
                min_width: 140.0,
                max_width: 240.0,
                ..Default::default()
            },
            "text-align",
        );
    }
    for overflow in [
        TextOverflow::Clip,
        TextOverflow::Visible,
        TextOverflow::Ellipsis,
        TextOverflow::StartEllipsis,
        TextOverflow::MiddleEllipsis,
    ] {
        for soft_wrap in [true, false] {
            for max_width in [42.0, 300.0] {
                check_case(
                    &roboto,
                    &CaseOptions {
                        text: "Longer ASCII label with spaces",
                        lengths: ParagraphLengths {
                            first_line_indent: 14.0,
                            rest_line_indent: 6.0,
                            ..ParagraphLengths::default()
                        },
                        max_width,
                        options: TextLayoutOptions {
                            overflow,
                            soft_wrap,
                            max_lines: 2,
                            min_lines: 1,
                        },
                        ..Default::default()
                    },
                    "overflow-indent",
                );
            }
        }
    }
    let test_mono = FontFamilyResolver::new([typeface(TEST_MONO)]);
    for (text, dir) in [
        ("trailing ", TextDirection::Ltr),
        ("tab\tsep", TextDirection::Ltr),
        ("12345", TextDirection::ContentOrRtl),
        ("12345", TextDirection::Rtl),
        ("Abc12", TextDirection::ContentOrRtl),
        ("", TextDirection::Ltr),
    ] {
        check_case(
            &test_mono,
            &CaseOptions {
                text,
                weight: 700,
                style: FontStyle::Italic,
                paragraph: ParagraphStyle {
                    text_direction: dir,
                    ..ParagraphStyle::default()
                },
                ..Default::default()
            },
            "direction-controls-synthesis",
        );
    }
    let fallback = FontFamilyResolver::new([typeface(TEST_MONO), typeface(ROBOTO)]);
    check_case(
        &fallback,
        &CaseOptions {
            text: "Fallback 99",
            ..Default::default()
        },
        "multi-face-fallback",
    );
}
