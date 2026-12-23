// The storage laying texts out takes.

use std::alloc::System;

use cranpose_text::{
    FontFamily, FontFamilyResolver, FontRequest, FontStyle, FontWeight, LayoutInput,
    ParagraphLengths, ParagraphStyle, ShapingSpan, TextLayoutOptions, TextLayouter, Typeface,
};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, Stats, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[macro_use]
#[path = "../../../coroflow/tests/support/main_thread_test.rs"]
mod main_thread_test;

fn layouts_stay_within_their_storage() {
    a_line_limit_bounds_the_lines_a_text_is_broken_into();
    #[cfg(feature = "hyphenation-embedded")]
    hyphenation_takes_no_storage_for_a_word();
}

main_thread_test!(layouts_stay_within_their_storage);

fn resolver() -> FontFamilyResolver {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../benchmarks/compose-vs-cranpose/fonts/Roboto-Regular.ttf"
    );
    let bytes = std::fs::read(path).unwrap_or_else(|error| panic!("{path}: {error}"));
    FontFamilyResolver::new([Typeface::from_bytes(bytes).expect("Roboto is a font")])
}

// What laying `text` out `width` wide in `layouter` takes.
fn layout_takes(
    layouter: &mut TextLayouter,
    resolver: &FontFamilyResolver,
    (text, paragraph): (&str, &ParagraphStyle),
    width: f32,
    options: TextLayoutOptions,
) -> Stats {
    let family = FontFamily::Default;
    let spans = [ShapingSpan {
        range: 0..text.len(),
        font: FontRequest {
            family: &family,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        },
        size: 16.0,
        features: &[],
        language: None,
        letter_spacing: None,
        baseline_shift: 0.0,
    }];
    let input = LayoutInput {
        text,
        spans: &spans,
        paragraph,
        lengths: ParagraphLengths::default(),
        min_width: 0.0,
        max_width: width,
        options,
    };
    let region = Region::new(GLOBAL);
    let laid = layouter.layout(&input, resolver);
    let taken = region.change();
    drop(laid);
    taken
}

fn a_line_limit_bounds_the_lines_a_text_is_broken_into() {
    let resolver = resolver();
    let text = "a ".repeat(4_000);
    let paragraph = ParagraphStyle::default();
    let one_line = TextLayoutOptions {
        max_lines: 1,
        ..TextLayoutOptions::default()
    };
    let bytes = |width| {
        let mut layouter = TextLayouter::default();
        let warm = ("b c", &paragraph);
        layout_takes(&mut layouter, &resolver, warm, 12.0, one_line);
        let text = (text.as_str(), &paragraph);
        layout_takes(&mut layouter, &resolver, text, width, one_line).bytes_allocated
    };

    // A line of one word, and one of half the text.
    let (narrow, wide) = (bytes(12.0), bytes(25_000.0));

    assert!(narrow <= wide, "{narrow} bytes in place of {wide}");
}

#[cfg(feature = "hyphenation-embedded")]
fn hyphenation_takes_no_storage_for_a_word() {
    let words = ["Understanding", "international", "CHARACTERISTICS", "Übung"];
    let mut hyphenator = cranpose_text::Hyphenator::default();
    let mut points = Vec::with_capacity(64);
    let mut hyphenate = || {
        for word in words {
            points.clear();
            hyphenator.break_points(Some("de_DE"), word, &mut points);
            hyphenator.break_points(Some("en-US"), word, &mut points);
        }
    };
    hyphenate();

    let region = Region::new(GLOBAL);
    hyphenate();

    assert_eq!(region.change().allocations, 0);
}
