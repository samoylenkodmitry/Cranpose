use cranpose_text::{
    FontFamily, FontFamilyResolver, LayoutInput, LineHeightAlignment, LineHeightMode,
    LineHeightStyle, LineHeightTrim, ParagraphLengths, ParagraphStyle, ShapingSpan, TextLayout,
    TextLayoutOptions, TextLayouter, TextUnit,
};

use crate::fonts::{ARABIC_VF, ROBOTO, span, typeface};

const TEXT: &str = "The quick brown fox jumps over the lazy dog";

fn layout(
    resolver: &FontFamilyResolver,
    text: &str,
    paragraph: &ParagraphStyle,
    lengths: ParagraphLengths,
    width: f32,
    letter_spacing: f32,
) -> TextLayout {
    let options = TextLayoutOptions::default();
    layout_with(
        resolver,
        text,
        paragraph,
        lengths,
        (width, letter_spacing),
        options,
    )
}

fn layout_with(
    resolver: &FontFamilyResolver,
    text: &str,
    paragraph: &ParagraphStyle,
    lengths: ParagraphLengths,
    (width, letter_spacing): (f32, f32),
    options: TextLayoutOptions,
) -> TextLayout {
    let family = FontFamily::Default;
    let spans = [ShapingSpan {
        letter_spacing: Some(letter_spacing),
        ..span(0..text.len(), &family, 400)
    }];
    TextLayouter::default().layout(
        &LayoutInput {
            text,
            spans: &spans,
            paragraph,
            lengths,
            min_width: 0.0,
            max_width: width,
            options,
        },
        resolver,
    )
}

fn line_height(trim: LineHeightTrim) -> ParagraphStyle {
    ParagraphStyle {
        line_height: TextUnit::Sp(40.0),
        line_height_style: Some(LineHeightStyle {
            alignment: LineHeightAlignment::Proportional,
            trim,
            mode: LineHeightMode::Fixed,
        }),
        ..ParagraphStyle::default()
    }
}

fn tall() -> ParagraphLengths {
    ParagraphLengths {
        line_height: Some(40.0),
        ..ParagraphLengths::default()
    }
}

#[test]
fn every_line_takes_the_asked_line_height() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);

    let laid = layout(
        &resolver,
        TEXT,
        &line_height(LineHeightTrim::None),
        tall(),
        120.0,
        0.0,
    );

    assert!(laid.line_count() > 2);
    for line in 0..laid.line_count() {
        let height = laid.line_bottom(line) - laid.line_top(line);
        assert!((height - 40.0).abs() < 0.01, "line {line}: {height}");
    }
    assert!((laid.height() - 40.0 * line_count(&laid)).abs() < 0.01);
}

#[test]
fn trimming_takes_the_leading_off_the_first_top_and_the_last_bottom() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let full = layout(
        &resolver,
        TEXT,
        &line_height(LineHeightTrim::None),
        tall(),
        120.0,
        0.0,
    );

    let trimmed = layout(
        &resolver,
        TEXT,
        &line_height(LineHeightTrim::Both),
        tall(),
        120.0,
        0.0,
    );

    let last = trimmed.line_count() - 1;
    let height = |laid: &TextLayout, line: usize| laid.line_bottom(line) - laid.line_top(line);
    assert!(height(&trimmed, 0) < 40.0 && height(&trimmed, last) < 40.0);
    assert!((height(&trimmed, 1) - 40.0).abs() < 0.01);
    assert!(trimmed.height() < full.height());
    assert!(trimmed.line_baseline(0) < full.line_baseline(0));
}

#[test]
fn min_lines_of_a_trimmed_text_add_whole_line_advances() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let style = line_height(LineHeightTrim::Both);
    let three = layout(&resolver, "a\na\na", &style, tall(), 120.0, 0.0);

    let options = TextLayoutOptions {
        min_lines: 3,
        ..TextLayoutOptions::default()
    };
    let short = layout_with(&resolver, "a", &style, tall(), (120.0, 0.0), options);

    let advance = three.line_baseline(1) - three.line_baseline(0);
    assert!((advance - 40.0).abs() < 0.01, "advance {advance}");
    assert!((short.line_advance() - advance).abs() < 0.01);
    let (short, three) = (short.height(), three.height());
    assert!((short - three).abs() < 0.01, "{short} against {three}");
}

fn line_count(laid: &TextLayout) -> f32 {
    f32::from(u16::try_from(laid.line_count()).expect("few lines"))
}

#[test]
fn indents_move_and_narrow_the_first_and_the_other_lines() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(ARABIC_VF)]);
    let lengths = ParagraphLengths {
        first_line_indent: 30.0,
        rest_line_indent: 10.0,
        ..ParagraphLengths::default()
    };
    let paragraph = ParagraphStyle::default();

    let latin = layout(&resolver, TEXT, &paragraph, lengths, 200.0, 0.0);
    let arabic = layout(
        &resolver,
        "مرحبا بالعالم، هذه جملة اختبار طويلة جدا",
        &paragraph,
        lengths,
        200.0,
        0.0,
    );

    assert!((latin.line_left(0) - 30.0).abs() < 0.01);
    assert!((latin.line_left(1) - 10.0).abs() < 0.01);
    assert!((0..latin.line_count()).all(|line| latin.line_right(line) <= 200.0));
    // Right to left, the indents come off the right of the paragraph's
    // width, its widest line's.
    let right = arabic.width();
    assert!(
        (arabic.line_right(0) - (right - 30.0)).abs() < 0.01,
        "{}",
        arabic.line_right(0)
    );
    assert!(
        (arabic.line_right(1) - (right - 10.0)).abs() < 0.01,
        "{}",
        arabic.line_right(1)
    );
}

#[test]
fn a_line_alone_starts_at_the_first_line_indent() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let lengths = ParagraphLengths {
        first_line_indent: 30.0,
        rest_line_indent: 10.0,
        ..ParagraphLengths::default()
    };

    let laid = layout(
        &resolver,
        "Tea",
        &ParagraphStyle::default(),
        lengths,
        200.0,
        0.0,
    );

    assert_eq!(laid.line_count(), 1);
    assert!(
        (laid.line_left(0) - 30.0).abs() < 0.01,
        "{}",
        laid.line_left(0)
    );
}

#[test]
fn letter_spacing_widens_each_character_except_in_joined_scripts() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(ARABIC_VF)]);
    let paragraph = ParagraphStyle::default();
    let width = |text, spacing| {
        layout(
            &resolver,
            text,
            &paragraph,
            ParagraphLengths::default(),
            f32::INFINITY,
            spacing,
        )
        .width()
    };

    assert!((width("abc", 5.0) - width("abc", 0.0) - 15.0).abs() < 0.01);
    assert!((width("مرحبا", 5.0) - width("مرحبا", 0.0)).abs() < 0.01);
}

// "Hamburg" in 16, 48 and 16 pixels on a line each, in lines asked 24 high.
fn mixed_sizes(mode: LineHeightMode, trim: LineHeightTrim) -> TextLayout {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let family = FontFamily::Default;
    let text = "Hamburg\nHamburg\nHamburg";
    let spans = [(0..8, 16.0), (8..16, 48.0), (16..23, 16.0)].map(|(range, size)| ShapingSpan {
        size,
        ..span(range, &family, 400)
    });
    let paragraph = ParagraphStyle {
        line_height: TextUnit::Sp(24.0),
        line_height_style: Some(LineHeightStyle {
            alignment: LineHeightAlignment::Center,
            trim,
            mode,
        }),
        ..ParagraphStyle::default()
    };
    TextLayouter::default().layout(
        &LayoutInput {
            text,
            spans: &spans,
            paragraph: &paragraph,
            lengths: ParagraphLengths {
                line_height: Some(24.0),
                ..ParagraphLengths::default()
            },
            min_width: 0.0,
            max_width: 400.0,
            options: TextLayoutOptions::default(),
        },
        &resolver,
    )
}

fn heights(laid: &TextLayout) -> Vec<f32> {
    (0..laid.line_count())
        .map(|line| laid.line_bottom(line) - laid.line_top(line))
        .collect()
}

#[test]
fn every_line_takes_the_height_and_baseline_of_the_first() {
    for mode in [
        LineHeightMode::Fixed,
        LineHeightMode::Minimum,
        LineHeightMode::Tight,
    ] {
        let laid = mixed_sizes(mode, LineHeightTrim::None);

        assert_eq!(heights(&laid), [24.0; 3], "{mode:?}");
        let first = laid.line_baseline(0);
        for line in 0..3 {
            let below_top = laid.line_baseline(line) - laid.line_top(line);
            assert_eq!(below_top, first, "{mode:?} {line}");
        }
    }
}

#[test]
fn a_line_worked_out_for_itself_takes_the_room_its_fonts_need() {
    let laid = mixed_sizes(LineHeightMode::PerLine, LineHeightTrim::None);

    // Roboto is 1900 units up and 500 down in an em of 2048.
    let natural = (1900.0_f32 * 48.0 / 2048.0).round() + (500.0_f32 * 48.0 / 2048.0).round();
    assert_eq!(heights(&laid), [24.0, natural, 24.0]);
    let below_top = |line| laid.line_baseline(line) - laid.line_top(line);
    assert_eq!(below_top(0), below_top(2));
    assert_eq!(below_top(1), (1900.0_f32 * 48.0 / 2048.0).round());
}

#[test]
fn the_last_line_worked_out_for_itself_gives_back_its_own_leading() {
    let none = mixed_sizes(LineHeightMode::PerLine, LineHeightTrim::None);
    let both = mixed_sizes(LineHeightMode::PerLine, LineHeightTrim::Both);

    // The fonts of 16 pixels take 19 of the 24, and the odd pixel is below.
    assert_eq!(none.line_baseline(0) - both.line_baseline(0), 2.0);
    assert_eq!(none.height() - both.height(), 5.0);
    assert_eq!(heights(&both)[1], heights(&none)[1]);
}

#[test]
fn lines_with_no_asked_height_take_the_room_their_fonts_need() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(ARABIC_VF)]);
    let laid = layout(
        &resolver,
        "abc\nسلام\nabc",
        &ParagraphStyle::default(),
        ParagraphLengths::default(),
        400.0,
        0.0,
    );

    let heights = heights(&laid);
    assert_eq!(heights[0], heights[2]);
    assert!(heights[1] > heights[0], "{heights:?}");
}
