// The storage laying texts out takes.

use std::alloc::System;

use cranpose_text::{
    FontFamily, FontFamilyResolver, FontFeature, FontRequest, FontStyle, FontWeight, LayoutInput,
    ParagraphLengths, ParagraphStyle, ShapingSpan, TextLayoutOptions, TextLayouter, Typeface,
    font_feature_settings,
};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, Stats, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[macro_use]
#[path = "../../../coroflow/tests/support/main_thread_test.rs"]
mod main_thread_test;

fn layouts_stay_within_their_storage() {
    a_line_limit_bounds_the_lines_a_text_is_broken_into();
    the_plans_of_many_instances_stay_within_their_bytes();
    a_font_the_app_drops_gives_its_file_back();
    #[cfg(feature = "hyphenation-embedded")]
    hyphenation_takes_no_storage_for_a_word();
}

main_thread_test!(layouts_stay_within_their_storage);

const ROBOTO: &str = "benchmarks/compose-vs-cranpose/fonts/Roboto-Regular.ttf";
const DEVANAGARI_VF: &str = "crates/cranpose-fonts/assets/NotoSansDevanagari-VF.ttf";

fn resolver(path: &str) -> FontFamilyResolver {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let bytes =
        std::fs::read(format!("{root}/{path}")).unwrap_or_else(|error| panic!("{path}: {error}"));
    FontFamilyResolver::new([Typeface::from_bytes(bytes).expect("the file is a font")])
}

// `text` in one span at 16 pixels and `weight`, with `features`.
fn span<'a>(
    text: &str,
    family: &'a FontFamily,
    weight: u16,
    features: &'a [FontFeature],
) -> ShapingSpan<'a> {
    ShapingSpan {
        range: 0..text.len(),
        font: FontRequest {
            family,
            weight: FontWeight::new(weight),
            style: FontStyle::Normal,
        },
        size: 16.0,
        features,
        language: None,
        letter_spacing: None,
        baseline_shift: 0.0,
    }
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
    let spans = [span(text, &family, 400, &[])];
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
    let resolver = resolver(ROBOTO);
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

// The bytes `run` leaves allocated.
fn keeps(run: impl FnOnce()) -> isize {
    let region = Region::new(GLOBAL);
    run();
    let change = region.change();
    let bytes = |count| isize::try_from(count).expect("a small run");
    bytes(change.bytes_allocated) - bytes(change.bytes_deallocated)
}

fn the_plans_of_many_instances_stay_within_their_bytes() {
    let resolver = resolver(DEVANAGARI_VF);
    let paragraph = ParagraphStyle::default();
    let family = FontFamily::Default;
    let settings = [
        "", "kern 0", "liga 0", "ss01", "ss02", "ss03", "ss04", "ss05",
    ]
    .map(|setting| font_feature_settings(setting).collect::<Vec<_>>());
    let mut layouter = TextLayouter::default();
    let mut instances = |weights: std::ops::Range<u16>| {
        for weight in weights {
            for features in &settings {
                let text = "क्षत्रिय";
                let spans = [span(text, &family, 100 + 50 * weight, features)];
                let input = LayoutInput {
                    text,
                    spans: &spans,
                    paragraph: &paragraph,
                    lengths: ParagraphLengths::default(),
                    min_width: 0.0,
                    max_width: f32::INFINITY,
                    options: TextLayoutOptions::default(),
                };
                layouter.layout(&input, &resolver);
            }
        }
    };

    instances(0..1);
    let more = keeps(|| instances(1..17));

    assert!(more < 256 * 1024, "{more} bytes for sixteen more instances");
}

fn a_font_the_app_drops_gives_its_file_back() {
    let mut layouter = TextLayouter::default();
    let paragraph = ParagraphStyle::default();
    let dropped = resolver(DEVANAGARI_VF);
    let text = ("क्षत्रिय", &paragraph);
    let options = TextLayoutOptions::default();
    layout_takes(&mut layouter, &dropped, text, 100.0, options);

    let left = keeps(|| {
        layouter.forget_faces();
        drop(dropped);
    });

    let file = std::fs::metadata(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../cranpose-fonts/assets/NotoSansDevanagari-VF.ttf"
    ));
    let file = isize::try_from(file.expect("the font is a file").len()).expect("a small file");
    assert!(-left >= file, "{left} bytes left of a file of {file}");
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
