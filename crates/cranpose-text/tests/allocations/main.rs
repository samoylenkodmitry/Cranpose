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
    a_page_of_many_instances_stops_making_plans();
    a_font_the_app_drops_gives_its_file_back();
    #[cfg(feature = "hyphenation")]
    hyphenation_takes_no_storage_for_a_word();
}

main_thread_test!(layouts_stay_within_their_storage);

const ROBOTO: &str = "benchmarks/compose-vs-cranpose/fonts/Roboto-Regular.ttf";
const DEVANAGARI_VF: &str = "crates/cranpose-fonts/assets/NotoSansDevanagari-VF.ttf";
const ARABIC_VF: &str = "crates/cranpose-fonts/assets/NotoSansArabic-VF.ttf";
// Settings of the features of a font, each a plan of its own.
const SETTINGS: [&str; 8] = [
    "", "kern 0", "liga 0", "ss01", "ss02", "ss03", "ss04", "ss05",
];

fn typeface(path: &str) -> Typeface {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let bytes =
        std::fs::read(format!("{root}/{path}")).unwrap_or_else(|error| panic!("{path}: {error}"));
    Typeface::from_bytes(bytes).expect("the file is a font")
}

fn resolver(path: &str) -> FontFamilyResolver {
    FontFamilyResolver::new([typeface(path)])
}

// Lays `text` out at each of `weights` with each of `SETTINGS`.
fn lay_out_instances(
    layouter: &mut TextLayouter,
    resolver: &FontFamilyResolver,
    text: &str,
    weights: impl IntoIterator<Item = u16>,
) {
    let family = FontFamily::Default;
    let paragraph = ParagraphStyle::default();
    for weight in weights {
        for setting in SETTINGS {
            let features: Vec<_> = font_feature_settings(setting).collect();
            let spans = [span(text, &family, weight, &features)];
            let input = LayoutInput {
                text,
                spans: &spans,
                placeholders: None,
                paragraph: &paragraph,
                lengths: ParagraphLengths::default(),
                min_width: 0.0,
                max_width: f32::INFINITY,
                options: TextLayoutOptions::default(),
            };
            layouter.layout(&input, resolver);
        }
    }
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
        placeholders: None,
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
    let mut layouter = TextLayouter::default();
    let mut instances = |numbers: std::ops::Range<u16>| {
        let weights = numbers.map(|number| 100 + 50 * number);
        lay_out_instances(&mut layouter, &resolver, "क्षत्रिय", weights);
    };

    instances(0..1);
    let more = keeps(|| instances(1..17));

    assert!(more < 256 * 1024, "{more} bytes for sixteen more instances");
}

fn a_page_of_many_instances_stops_making_plans() {
    let resolver = FontFamilyResolver::new([DEVANAGARI_VF, ARABIC_VF].map(typeface));
    // What a frame allocates that lays texts of so many weights in two
    // scripts out again, once five frames have, and what the layouter keeps.
    let page = |weights: u16| {
        let mut layouter = TextLayouter::default();
        let mut frame = || {
            for text in ["क्षत्रिय", "سلام"] {
                let weights = (1..=weights).map(|weight| 100 * weight);
                lay_out_instances(&mut layouter, &resolver, text, weights);
            }
        };
        let kept = keeps(|| (0..5).for_each(|_| frame()));
        let region = Region::new(GLOBAL);
        frame();
        (region.change().bytes_allocated, kept)
    };

    let (small, _) = page(1);
    let (large, kept) = page(8);

    assert!(
        large <= 8 * small,
        "{large} bytes a frame, {small} for an eighth"
    );
    assert!(kept > 256 * 1024, "the plans of the page take {kept} bytes");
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

#[cfg(feature = "hyphenation")]
fn hyphenation_takes_no_storage_for_a_word() {
    let words = ["Understanding", "international", "CHARACTERISTICS", "Übung"];
    let mut hyphenator = cranpose_text::Hyphenator::default();
    hyphenator.set_dictionaries(cranpose_text::hyphenation_dictionaries::ALL);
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
