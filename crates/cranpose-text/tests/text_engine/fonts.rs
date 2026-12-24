// The repository's fonts, read for tests.

use std::{ops::Range, sync::LazyLock};

use cranpose_text::{
    FontFamily, FontFamilyResolver, FontRequest, FontStyle, FontWeight, LayoutInput,
    ParagraphLengths, ParagraphStyle, ShapingSpan, TextLayout, TextLayoutOptions, TextLayouter,
    Typeface,
};

pub(crate) const ROBOTO: &str = "benchmarks/compose-vs-cranpose/fonts/Roboto-Regular.ttf";
pub(crate) const ROBOTO_MEDIUM: &str = "benchmarks/compose-vs-cranpose/fonts/Roboto-Medium.ttf";
pub(crate) const ROBOTO_BOLD: &str = "benchmarks/compose-vs-cranpose/fonts/Roboto-Bold.ttf";
pub(crate) const DEJAVU: &str = "apps/desktop-demo/assets/leetcodedaily/fonts/DejaVuSans.ttf";
pub(crate) const DEJAVU_MONO: &str =
    "apps/desktop-demo/assets/leetcodedaily/fonts/DejaVuSansMono.ttf";
pub(crate) const MONASPACE_VF: &str =
    "apps/desktop-demo/assets/leetcodedaily/fonts/MonaspaceKryptonVarVF.ttf";
// Every character 0.6 em wide.
pub(crate) const TEST_MONO: &str = "crates/cranpose-ui/assets/CranposeTestMono.ttf";
pub(crate) const TWEMOJI: &str = "apps/desktop-demo/assets/TwemojiMozilla.ttf";
pub(crate) const NOTO_SANS_LATIN: &str = "apps/esp32-demo/assets/NotoSans-Latin.ttf";
pub(crate) const NOTO_SANS_MERGED: &str = "apps/desktop-demo/assets/NotoSansMerged.ttf";
pub(crate) const ARABIC_VF: &str = "crates/cranpose-fonts/assets/NotoSansArabic-VF.ttf";
pub(crate) const DEVANAGARI_VF: &str = "crates/cranpose-fonts/assets/NotoSansDevanagari-VF.ttf";
pub(crate) const ARABIC: &str =
    "crates/cranpose-render/common/tests/fixtures/localization/Arabic.ttf";
pub(crate) const CAPRASIMO: &str = "apps/desktop-demo/assets/explainer/Caprasimo-Regular.ttf";
pub(crate) const DEVANAGARI: &str =
    "crates/cranpose-render/common/tests/fixtures/localization/Devanagari.ttf";
// Built by `scripts/fonts/make_test_contexts.py`: a contextual rule of each
// kind, each taking wider alternates of the letters it reads.
pub(crate) const TEST_CONTEXTS: &str = "crates/cranpose-text/tests/fonts/CranposeTestContexts.ttf";
// Built by `scripts/fonts/make_test_deltas.py`: letters that draw one box and
// widen it alike, each naming the points it moves in another way.
pub(crate) const TEST_DELTAS: &str = "crates/cranpose-text/tests/fonts/CranposeTestDeltas.ttf";
// Built by `scripts/fonts/make_test_han.py`: fonts with the same characters
// that draw them for Simplified Chinese and for Korean by their name, for
// Japanese by their design languages and for Traditional Chinese by their code
// page.
pub(crate) const TEST_HAN_SC: &str = "crates/cranpose-text/tests/fonts/CranposeTestHanSC.ttf";
pub(crate) const TEST_HAN_KR: &str = "crates/cranpose-text/tests/fonts/CranposeTestHanKR.ttf";
pub(crate) const TEST_HAN_DESIGN: &str =
    "crates/cranpose-text/tests/fonts/CranposeTestHanDesign.ttf";
pub(crate) const TEST_HAN_PAGE: &str = "crates/cranpose-text/tests/fonts/CranposeTestHanPage.ttf";
pub(crate) const TEST_KERNS: &str = "crates/cranpose-text/tests/fonts/CranposeTestKerns.ttf";
// Built by `scripts/fonts/make_test_kern_table.py`: A and V, and T and o,
// kern in a `kern` table, and the font has no GPOS table.
pub(crate) const TEST_KERN_TABLE: &str =
    "crates/cranpose-text/tests/fonts/CranposeTestKernTable.ttf";
// Built by `scripts/fonts/make_test_space_kerns.py`: in Latin class pairs
// move the space after T, V, W and Y and before A and L, in Cyrillic a pair
// moves it before Te, and f and i, and a and a, join.
pub(crate) const TEST_SPACE_KERNS: &str =
    "crates/cranpose-text/tests/fonts/CranposeTestSpaceKerns.ttf";
pub(crate) const TEST_SUBSTITUTIONS: &str =
    "crates/cranpose-text/tests/fonts/CranposeTestSubstitutions.ttf";
pub(crate) const TEST_WIDE: &str = "crates/cranpose-text/tests/fonts/CranposeTestWide.ttf";

// The bytes of the font at `path`, relative to the repository root.
pub(crate) fn bytes(path: &str) -> Vec<u8> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    std::fs::read(format!("{root}/{path}")).unwrap_or_else(|error| panic!("{path}: {error}"))
}

// The font at `path` read with no declared family.
pub(crate) fn typeface(path: &str) -> Typeface {
    Typeface::from_bytes(bytes(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
}

// A span of `range` at 16 pixels in `family` at `weight`, with no features or
// language.
pub(crate) fn span(range: Range<usize>, family: &FontFamily, weight: u16) -> ShapingSpan<'_> {
    ShapingSpan {
        range,
        font: FontRequest {
            family,
            weight: FontWeight::new(weight),
            style: FontStyle::Normal,
        },
        size: 16.0,
        features: &[],
        language: None,
        letter_spacing: None,
        baseline_shift: 0.0,
    }
}

// Lays `text` out in one span of the default family at 400, with
// `paragraph`, `width` and `options`.
pub(crate) fn lay_out(
    resolver: &FontFamilyResolver,
    text: &str,
    paragraph: &ParagraphStyle,
    width: f32,
    options: TextLayoutOptions,
) -> TextLayout {
    lay_out_with(
        resolver,
        text,
        (paragraph, ParagraphLengths::default()),
        width,
        options,
    )
}

// A layouter that hyphenates every language, where it hyphenates.
pub(crate) fn layouter() -> TextLayouter {
    #[cfg(feature = "hyphenation")]
    {
        let mut layouter = TextLayouter::default();
        layouter
            .hyphenator_mut()
            .set_dictionaries(cranpose_text::hyphenation_dictionaries::ALL);
        layouter
    }
    #[cfg(not(feature = "hyphenation"))]
    TextLayouter::default()
}

// The text of each line of `laid`, a layout of `text`.
pub(crate) fn line_texts<'a>(laid: &TextLayout, text: &'a str) -> Vec<&'a str> {
    (0..laid.line_count())
        .map(|line| {
            text.get(laid.line_start(line)..laid.line_end(line))
                .expect("lines end on boundaries")
        })
        .collect()
}

// Lays `text` out in one span of the default family at 400, with
// `paragraph`, `lengths` and `options`, exactly `width` wide when it is
// finite, as text filling a fixed width is.
pub(crate) fn lay_out_with(
    resolver: &FontFamilyResolver,
    text: &str,
    style: (&ParagraphStyle, ParagraphLengths),
    width: f32,
    options: TextLayoutOptions,
) -> TextLayout {
    let min_width = if width.is_finite() { width } else { 0.0 };
    lay_out_between(resolver, (text, 16.0), style, (min_width, width), options)
}

// `text` in `spans` with the plain paragraph, options and lengths, at any width.
pub(crate) fn plain_input<'a>(text: &'a str, spans: &'a [ShapingSpan<'a>]) -> LayoutInput<'a> {
    static PLAIN: LazyLock<ParagraphStyle> = LazyLock::new(ParagraphStyle::default);
    LayoutInput {
        text,
        spans,
        placeholders: None,
        paragraph: &PLAIN,
        lengths: ParagraphLengths::default(),
        min_width: 0.0,
        max_width: f32::INFINITY,
        options: TextLayoutOptions::default(),
    }
}

// Lays `text` out in one span of the default family at 400 and `size`, with
// `paragraph`, `lengths` and `options`, from `min_width` up to `max_width`.
pub(crate) fn lay_out_between(
    resolver: &FontFamilyResolver,
    (text, size): (&str, f32),
    (paragraph, lengths): (&ParagraphStyle, ParagraphLengths),
    (min_width, max_width): (f32, f32),
    options: TextLayoutOptions,
) -> TextLayout {
    let family = FontFamily::Default;
    let spans = [ShapingSpan {
        size,
        ..span(0..text.len(), &family, 400)
    }];
    layouter().layout(
        &LayoutInput {
            paragraph,
            lengths,
            min_width,
            max_width,
            options,
            ..plain_input(text, &spans)
        },
        resolver,
    )
}
