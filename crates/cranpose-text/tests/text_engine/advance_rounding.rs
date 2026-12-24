use cranpose_text::{
    AdvanceRounding, FontFamily, FontFamilyResolver, LayoutInput, ParagraphLengths, ParagraphStyle,
    ShapingSpan, TextLayout, TextLayoutOptions, TextLayouter,
};

use crate::fonts::{NOTO_SANS_LATIN, ROBOTO, ROBOTO_BOLD, span, typeface};

const TITLE: &str = "Commodo esse aliquip amet";
const DENSITY: f32 = 2.625;

// One text to lay out in `ROBOTO_BOLD` or another font alone.
#[derive(Clone, Copy)]
struct Text {
    text: &'static str,
    size: f32,
    grid: f32,
    letter_spacing: Option<f32>,
    advances: AdvanceRounding,
    max_width: f32,
}

const TITLE_TEXT: Text = Text {
    text: TITLE,
    size: 13.0,
    grid: DENSITY,
    letter_spacing: None,
    advances: AdvanceRounding::Glyphs,
    max_width: f32::INFINITY,
};

fn with_input<R>(asked: Text, read: impl FnOnce(&LayoutInput<'_>) -> R) -> R {
    let family = FontFamily::Default;
    let spans = [ShapingSpan {
        size: asked.size,
        letter_spacing: asked.letter_spacing,
        ..span(0..asked.text.len(), &family, 400)
    }];
    read(&LayoutInput {
        text: asked.text,
        spans: &spans,
        placeholders: None,
        paragraph: &ParagraphStyle::default(),
        lengths: ParagraphLengths {
            grid: asked.grid,
            advances: asked.advances,
            ..ParagraphLengths::default()
        },
        min_width: 0.0,
        max_width: asked.max_width,
        options: TextLayoutOptions::default(),
    })
}

fn lay_out(resolver: &FontFamilyResolver, asked: Text) -> TextLayout {
    with_input(asked, |input| {
        TextLayouter::default().layout(input, resolver)
    })
}

// Where the glyphs of the first line of `laid` start, in device pixels.
fn glyph_pixels(laid: &TextLayout) -> Vec<f32> {
    laid.glyph_runs(0)
        .flat_map(|run| {
            run.positions()
                .map(|glyph| glyph.x * DENSITY)
                .collect::<Vec<_>>()
        })
        .collect()
}

fn assert_near(found: &[f32], expected: &[f32]) {
    assert_eq!(
        found.len(),
        expected.len(),
        "each glyph has an expected place"
    );
    for (found, expected) in found.iter().zip(expected) {
        assert!(
            (found - expected).abs() < 0.1,
            "{found} in place of {expected}"
        );
    }
}

// The glyphs of the one line of `laid` move the pen by `advances` device
// pixels, and the line is as wide as all of them, up to a whole pixel.
fn assert_advances(laid: &TextLayout, advances: &[f32]) {
    let starts = glyph_pixels(laid);
    let steps: Vec<f32> = starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_near(&steps, &advances[..advances.len() - 1]);
    let width: f32 = advances.iter().sum();
    assert_near(&[laid.width() * DENSITY], &[width.ceil()]);
}

// "Barbara Turing" in Roboto as `Paint.getTextWidths` measures it with
// hinting on and subpixel text off: a size in pixels, then the advances on
// Android 10 (a Huawei Mate 20) and on Android 13 (a Galaxy Tab S7+).
const MEASURED: [(f32, [f32; 14], [f32; 14]); 3] = [
    (
        16.2,
        [
            10.0, 9.0, 5.0, 9.0, 9.0, 5.0, 9.0, 4.0, 9.0, 9.0, 5.0, 4.0, 9.0, 9.0,
        ],
        [
            10.0, 9.0, 5.0, 9.0, 9.0, 4.6875, 9.0, 4.0, 9.257_813, 9.0, 5.0, 4.0, 9.0, 9.0,
        ],
    ),
    (
        19.44,
        [
            12.0, 10.0, 6.0, 11.0, 10.0, 6.0, 10.0, 5.0, 10.0, 10.0, 6.0, 5.0, 11.0, 11.0,
        ],
        [
            12.0, 10.0, 6.0, 11.0, 10.0, 5.628_906, 10.0, 5.0, 10.117_188, 10.0, 6.0, 5.0, 11.0,
            11.0,
        ],
    ),
    (
        38.88,
        [
            24.0, 21.0, 13.0, 21.0, 21.0, 12.0, 21.0, 9.0, 21.0, 21.0, 13.0, 9.0, 21.0, 21.0,
        ],
        [
            24.0, 21.0, 13.0, 21.0, 21.0, 12.257_813, 21.0, 9.0, 21.238_281, 21.0, 13.0, 9.0, 21.0,
            21.0,
        ],
    ),
];

#[test]
fn static_text_advances_as_android_measures_it() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    for (pixels, android_10, android_13) in MEASURED {
        let text = Text {
            text: "Barbara Turing",
            size: pixels / DENSITY,
            ..TITLE_TEXT
        };
        let rounded = |advances| lay_out(&resolver, Text { advances, ..text });

        assert_advances(&rounded(AdvanceRounding::GlyphsAndSpacing), &android_10);
        assert_advances(&rounded(AdvanceRounding::Glyphs), &android_13);
    }
}

#[test]
fn letter_spacing_counts_at_the_size_text_measures_at() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let (pixels, android_10, android_13) = MEASURED[2];
    let text = Text {
        text: "Barbara Turing",
        size: pixels / DENSITY,
        letter_spacing: Some(0.07 * pixels / DENSITY),
        ..TITLE_TEXT
    };
    let rounded = |advances| lay_out(&resolver, Text { advances, ..text });

    // 0.07 em of the 38 pixels the text measures at.
    assert_advances(
        &rounded(AdvanceRounding::GlyphsAndSpacing),
        &android_10.map(|advance| advance + 3.0),
    );
    assert_advances(
        &rounded(AdvanceRounding::Glyphs),
        &android_13.map(|advance| advance + 2.66),
    );
}

#[test]
fn static_text_draws_at_whole_pixels_in_a_font_that_asks_for_them() {
    let drawn = |font: &str, pixels: f32, advances| {
        let text = Text {
            size: pixels / DENSITY,
            advances,
            ..TITLE_TEXT
        };
        let laid = lay_out(&FontFamilyResolver::new([typeface(font)]), text);
        let size = laid.glyph_runs(0).next().expect("the title draws").size;
        size * DENSITY
    };

    assert!((drawn(ROBOTO, 19.44, AdvanceRounding::Glyphs) - 19.0).abs() < 0.001);
    assert!((drawn(ROBOTO, 19.99, AdvanceRounding::Glyphs) - 20.0).abs() < 0.001);
    assert!((drawn(ROBOTO, 19.44, AdvanceRounding::None) - 19.44).abs() < 0.001);
    assert!((drawn(NOTO_SANS_LATIN, 19.44, AdvanceRounding::Glyphs) - 19.44).abs() < 0.001);
}

#[test]
fn a_text_wraps_where_its_whole_pixel_advances_stop_fitting() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO_BOLD)]);
    let whole = lay_out(&resolver, TITLE_TEXT).width();
    let lines = |max_width| {
        lay_out(
            &resolver,
            Text {
                max_width,
                ..TITLE_TEXT
            },
        )
        .line_count()
    };

    assert_eq!(lines(whole), 1);
    assert_eq!(lines(whole - 1.0 / DENSITY), 2);
}

#[test]
fn a_line_is_as_wide_as_its_whole_pixels_and_fits_that_width() {
    let face = typeface(ROBOTO_BOLD);
    // No pair of the title kerns.
    let units = TITLE.chars().map(|ch| {
        let glyph = face.glyph(ch).expect("Roboto has the letter");
        face.advance(glyph) / f32::from(face.units_per_em())
    });
    let units: Vec<f32> = units.collect();
    let resolver = FontFamilyResolver::new([face]);
    for size in 8..60_u8 {
        // FreeType rounds to a 64th of a pixel first.
        let advance = |units: &f32| ((units * f32::from(size) * 64.0).round() / 64.0).round();
        let pixels: f32 = units.iter().map(advance).sum();
        for grid in [2.625, 2.75, 3.0, 3.5] {
            let text = Text {
                size: f32::from(size) / grid,
                grid,
                ..TITLE_TEXT
            };
            let laid = lay_out(&resolver, text);
            let narrow = Text {
                max_width: laid.width(),
                ..text
            };

            let found = laid.width() * grid;
            assert!(
                (found - pixels).abs() < 0.01,
                "{found} in place of {pixels} at {size}, {grid}"
            );
            assert_eq!(laid.line_count(), 1, "{size} pixels at {grid}");
            assert_eq!(lay_out(&resolver, narrow).line_count(), 1);
        }
    }
}

#[test]
fn spacing_that_rounds_puts_its_larger_half_after_a_cluster() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let spaced = |pixels: f32, advances| {
        lay_out(
            &resolver,
            Text {
                text: "nnn",
                letter_spacing: Some(pixels / DENSITY),
                advances,
                ..TITLE_TEXT
            },
        )
    };
    let step = glyph_pixels(&spaced(0.0, AdvanceRounding::Glyphs))[1];

    let rounded = spaced(1.3, AdvanceRounding::GlyphsAndSpacing);
    let wide = spaced(2.6, AdvanceRounding::GlyphsAndSpacing);
    let even = spaced(1.6, AdvanceRounding::GlyphsAndSpacing);
    let kept = spaced(1.3, AdvanceRounding::Glyphs);

    let from = |lead: f32, step: f32| [lead, lead + step, lead + 2.0 * step];
    assert_near(&glyph_pixels(&rounded), &from(0.0, step + 1.0));
    assert_near(&glyph_pixels(&wide), &from(1.0, step + 3.0));
    assert_near(&glyph_pixels(&even), &from(1.0, step + 2.0));
    assert_near(&glyph_pixels(&kept), &from(0.65, step + 1.3));
}

#[test]
fn a_relayout_at_another_size_rounds_to_its_own_pixels() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let mut layouter = TextLayouter::default();
    let large = with_input(TITLE_TEXT, |input| layouter.layout(input, &resolver));
    let small = Text {
        size: 9.0,
        ..TITLE_TEXT
    };

    let relaid = with_input(small, |input| layouter.relayout(input, &resolver, &large));

    assert_near(
        &glyph_pixels(&relaid),
        &glyph_pixels(&lay_out(&resolver, small)),
    );
}
