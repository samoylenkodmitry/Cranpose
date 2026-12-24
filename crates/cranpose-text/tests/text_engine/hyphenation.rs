use cranpose_text::{
    FontFamily, FontFamilyResolver, GlyphId, HyphenationDictionary, HyphenationError, Hyphenator,
    Hyphens, LayoutInput, LineBreak, ParagraphLengths, ParagraphStyle, TextLayout,
    TextLayoutOptions, TextLayouter, Typeface, hyphenation_dictionaries,
};

use crate::fonts::{DEJAVU, ROBOTO, layouter, line_texts, span, typeface};

// The file that an app would register for American English.
const ENGLISH: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/en-us.hyphenation"));

// A hyphenator of every language.
fn hyphenator() -> Hyphenator {
    let mut hyphenator = Hyphenator::default();
    hyphenator.set_dictionaries(hyphenation_dictionaries::ALL);
    hyphenator
}

// Lays `text` out in Roboto at 16 pixels in the language `language`, with
// `hyphens` and `line_break`, `width` wide.
fn layout(
    resolver: &FontFamilyResolver,
    text: &str,
    (hyphens, line_break): (Hyphens, LineBreak),
    language: Option<&str>,
    width: f32,
) -> TextLayout {
    let family = FontFamily::Default;
    let mut spans = [span(0..text.len(), &family, 400)];
    spans[0].language = language;
    let paragraph = ParagraphStyle {
        hyphens,
        line_break,
        ..ParagraphStyle::default()
    };
    layouter().layout(
        &LayoutInput {
            text,
            spans: &spans,
            placeholders: None,
            paragraph: &paragraph,
            lengths: ParagraphLengths::default(),
            min_width: 0.0,
            max_width: width,
            options: TextLayoutOptions::default(),
        },
        resolver,
    )
}

fn unbroken(resolver: &FontFamilyResolver, text: &str) -> f32 {
    let laid = layout(
        resolver,
        text,
        (Hyphens::None, LineBreak::SIMPLE),
        None,
        f32::INFINITY,
    );
    laid.line_right(0) - laid.line_left(0)
}

// The glyph of the hyphen a hyphenated line ends with in `face`.
fn hyphen_glyph(face: &Typeface) -> Option<GlyphId> {
    face.glyph('\u{2010}').or_else(|| face.glyph('-'))
}

// The last glyph line `line` draws, from its right edge.
fn last_glyph(laid: &TextLayout, line: usize) -> Option<GlyphId> {
    laid.glyph_runs(line)
        .flat_map(|run| run.positions().collect::<Vec<_>>())
        .max_by(|a, b| a.x.total_cmp(&b.x))
        .map(|glyph| glyph.id)
}

const AUTO: (Hyphens, LineBreak) = (Hyphens::Auto, LineBreak::SIMPLE);

#[test]
fn a_word_wider_than_its_line_ends_the_line_at_a_hyphenation_point_with_a_hyphen() {
    let roboto = typeface(ROBOTO);
    let hyphen = hyphen_glyph(&roboto);
    let resolver = FontFamilyResolver::new([roboto]);
    let width = unbroken(&resolver, "Understand\u{2010}") + 0.5;

    let laid = layout(&resolver, "Understanding", AUTO, None, width);

    assert_eq!(line_texts(&laid, "Understanding"), ["Understand", "ing"]);
    assert_eq!(last_glyph(&laid, 0), hyphen);
    let hyphenated = laid.line_right(0) - laid.line_left(0);
    assert!(
        (hyphenated - unbroken(&resolver, "Understand\u{2010}")).abs() < 0.01,
        "{hyphenated}"
    );
}

#[test]
fn greedy_breaking_moves_a_word_to_the_next_line_before_it_hyphenates_it() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let text = "a understanding";
    let width = unbroken(&resolver, "understanding") + 0.5;
    assert!(unbroken(&resolver, "a understand\u{2010}") < width);

    let laid = layout(&resolver, text, AUTO, None, width);

    assert_eq!(line_texts(&laid, text), ["a ", "understanding"]);
}

#[test]
fn without_hyphens_auto_a_word_wider_than_its_line_breaks_between_clusters() {
    let roboto = typeface(ROBOTO);
    let hyphen = hyphen_glyph(&roboto);
    let resolver = FontFamilyResolver::new([roboto]);
    let width = unbroken(&resolver, "Understand\u{2010}") + 0.5;

    let laid = layout(
        &resolver,
        "Understanding",
        (Hyphens::None, LineBreak::SIMPLE),
        None,
        width,
    );

    assert!(laid.line_count() > 1);
    assert_ne!(last_glyph(&laid, 0), hyphen);
}

#[test]
fn a_word_in_a_language_without_patterns_breaks_between_clusters() {
    let roboto = typeface(ROBOTO);
    let hyphen = hyphen_glyph(&roboto);
    let resolver = FontFamilyResolver::new([roboto]);
    let width = unbroken(&resolver, "Understand\u{2010}") + 0.5;

    let american = layout(&resolver, "Understanding", AUTO, Some("en-US"), width);
    let unknown = layout(&resolver, "Understanding", AUTO, Some("ja"), width);

    assert_eq!(last_glyph(&american, 0), hyphen);
    assert!(unknown.line_count() > 1);
    assert_ne!(last_glyph(&unknown, 0), hyphen);
}

#[test]
fn even_breaking_hyphenates_a_word_when_that_evens_the_lines() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let text = "a understanding of a big understanding";
    let width = unbroken(&resolver, "understanding") + 0.5;
    assert!(unbroken(&resolver, "a understand\u{2010}") < width);

    let plain = layout(
        &resolver,
        text,
        (Hyphens::None, LineBreak::PARAGRAPH),
        None,
        width,
    );
    let hyphenated = layout(
        &resolver,
        text,
        (Hyphens::Auto, LineBreak::PARAGRAPH),
        None,
        width,
    );

    assert_eq!(
        line_texts(&plain, text),
        ["a ", "understanding ", "of a big ", "understanding"]
    );
    assert_eq!(
        line_texts(&hyphenated, text),
        ["a understand", "ing of a big ", "understanding"]
    );
}

// The first line of `word` in `language` in the font at `path`, as wide as
// `line`, and the glyphs that line and the next draw from left to right.
fn cut(path: &str, language: &str, word: &str, line: &str) -> (String, [Vec<GlyphId>; 2]) {
    let resolver = FontFamilyResolver::new([typeface(path)]);
    let width = unbroken(&resolver, line) + 0.5;
    let laid = layout(&resolver, word, AUTO, Some(language), width);
    (
        line_texts(&laid, word)[0].to_owned(),
        [0, 1].map(|line| drawn_glyphs(&laid, line)),
    )
}

fn drawn_glyphs(laid: &TextLayout, line: usize) -> Vec<GlyphId> {
    let mut glyphs: Vec<_> = laid
        .glyph_runs(line)
        .flat_map(|run| run.positions().collect::<Vec<_>>())
        .collect();
    glyphs.sort_by(|a, b| a.x.total_cmp(&b.x));
    glyphs.into_iter().map(|glyph| glyph.id).collect()
}

fn glyphs_of(path: &str, text: &str) -> Vec<GlyphId> {
    let face = typeface(path);
    text.chars()
        .map(|ch| face.glyph(ch).expect("the font has the character"))
        .collect()
}

#[test]
fn a_catalan_word_ends_its_line_with_a_hyphen_in_place_of_the_dot_of_a_double_l() {
    let (first, glyphs) = cut(ROBOTO, "ca", "col·legi", "col\u{2010}");

    assert_eq!(first, "col·");
    assert_eq!(glyphs[0], glyphs_of(ROBOTO, "col\u{2010}"));
    assert_eq!(glyphs[1], glyphs_of(ROBOTO, "legi"));
}

#[test]
fn a_polish_line_starts_with_the_hyphen_the_line_before_ends_at() {
    let cut_in = |language| cut(ROBOTO, language, "biało-czerwony", "czerwony\u{2010}");
    let (polish, [_, polish_next]) = cut_in("pl-PL");
    let (english, [_, english_next]) = cut_in("en");

    assert_eq!((polish.as_str(), english.as_str()), ("biało-", "biało-"));
    assert_eq!(polish_next, glyphs_of(ROBOTO, "\u{2010}czerwony"));
    assert_eq!(english_next, glyphs_of(ROBOTO, "czerwony"));
}

#[test]
fn an_armenian_line_ends_with_the_hyphen_of_its_script() {
    let word = "Հայաստանում";
    let resolver = FontFamilyResolver::new([typeface(DEJAVU)]);
    let width = unbroken(&resolver, "Հայաստա") + 0.5;

    let laid = layout(&resolver, word, AUTO, Some("hy"), width);

    assert!(laid.line_count() > 1);
    assert_eq!(last_glyph(&laid, 0), typeface(DEJAVU).glyph('\u{58a}'));
}

#[test]
fn a_line_ends_inside_a_kannada_word_with_nothing_to_show_it() {
    let word = "ಕರ್ನಾಟಕದಲ್ಲಿ";
    let roboto = typeface(ROBOTO);
    let hyphen = hyphen_glyph(&roboto);
    let resolver = FontFamilyResolver::new([roboto]);
    let width = 0.7 * unbroken(&resolver, word);

    let laid = layout(&resolver, word, AUTO, Some("kn"), width);
    let mut points = Vec::new();
    hyphenator().break_points(Some("kn"), word, &mut points);

    assert!(points.contains(&laid.line_end(0)), "{points:?}");
    assert_ne!(last_glyph(&laid, 0), hyphen);
}

#[test]
fn a_soft_hyphen_breaks_a_word_with_a_hyphen_when_hyphens_are_auto() {
    let roboto = typeface(ROBOTO);
    let hyphen = hyphen_glyph(&roboto);
    let resolver = FontFamilyResolver::new([roboto]);
    // Hebrew letters draw as the missing glyph, all as wide.
    for word in ["under\u{ad}standing", "שלום\u{ad}עולם"] {
        let (before, _) = word.split_once('\u{ad}').expect("a soft hyphen");
        let width = 0.7 * unbroken(&resolver, word);
        let lay_out = |hyphens| {
            let style = (hyphens, LineBreak::SIMPLE);
            layout(&resolver, word, style, None, width)
        };

        let auto = lay_out(Hyphens::Auto);
        let none = lay_out(Hyphens::None);

        assert_eq!(line_texts(&auto, word)[0], format!("{before}\u{ad}"));
        assert!(
            drawn_glyphs(&auto, 0)
                .iter()
                .any(|&glyph| Some(glyph) == hyphen)
        );
        assert!(
            !drawn_glyphs(&none, 0)
                .iter()
                .any(|&glyph| Some(glyph) == hyphen)
        );
        assert_ne!(line_texts(&none, word)[0], format!("{before}\u{ad}"));
    }
}

#[test]
fn a_relayout_at_a_wider_width_hyphenates_only_the_words_wider_than_its_lines() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let text = "a understanding";
    let family = FontFamily::Default;
    let spans = [span(0..text.len(), &family, 400)];
    let paragraph = ParagraphStyle {
        hyphens: Hyphens::Auto,
        line_break: LineBreak::SIMPLE,
        ..ParagraphStyle::default()
    };
    let input = |max_width| LayoutInput {
        text,
        spans: &spans,
        placeholders: None,
        paragraph: &paragraph,
        lengths: ParagraphLengths::default(),
        min_width: 0.0,
        max_width,
        options: TextLayoutOptions::default(),
    };
    let mut layouter = layouter();
    let narrow = layouter.layout(&input(unbroken(&resolver, "understand")), &resolver);
    assert_eq!(line_texts(&narrow, text), ["a ", "under", "standing"]);

    let wide = unbroken(&resolver, "understanding") + 0.5;
    let relaid = layouter.relayout(&input(wide), &resolver, &narrow);

    assert_eq!(line_texts(&relaid, text), ["a ", "understanding"]);
}

#[test]
fn only_the_languages_an_app_names_hyphenate() {
    let mut hyphenator = Hyphenator::default();
    let mut breaks_in = |languages: &'static [HyphenationDictionary]| {
        hyphenator.set_dictionaries(languages);
        ["en-US", "de-AT", "pl"].map(|locale| {
            let mut points = Vec::new();
            hyphenator.break_points(Some(locale), "administration", &mut points);
            !points.is_empty()
        })
    };

    assert_eq!(breaks_in(&[]), [false, false, false]);
    assert_eq!(
        breaks_in(&[hyphenation_dictionaries::GERMAN_1996]),
        [false, true, false]
    );
    assert_eq!(breaks_in(hyphenation_dictionaries::ALL), [true, true, true]);
}

#[test]
fn a_registered_dictionary_stays_when_an_app_names_its_languages() {
    let mut hyphenator = Hyphenator::default();
    hyphenator
        .register_dictionary("en-US", &mut { ENGLISH })
        .expect("the patterns of American English");
    let mut breaks_in = |languages: &'static [HyphenationDictionary]| {
        hyphenator.set_dictionaries(languages);
        ["en-US", "de-AT"].map(|locale| {
            let mut points = Vec::new();
            hyphenator.break_points(Some(locale), "administration", &mut points);
            !points.is_empty()
        })
    };

    assert_eq!(
        breaks_in(&[hyphenation_dictionaries::GERMAN_1996]),
        [true, true]
    );
    assert_eq!(breaks_in(&[]), [true, false]);
}

#[test]
fn the_same_languages_from_another_list_change_nothing() {
    static HOME: [HyphenationDictionary; 1] = [hyphenation_dictionaries::GERMAN_1996];
    static SETTINGS: [HyphenationDictionary; 1] = [hyphenation_dictionaries::GERMAN_1996];
    let mut hyphenator = Hyphenator::default();

    assert!(hyphenator.set_dictionaries(&HOME));
    assert!(!hyphenator.set_dictionaries(&SETTINGS));
    assert!(!hyphenator.set_dictionaries(&HOME));
    assert!(hyphenator.set_dictionaries(&[hyphenation_dictionaries::ENGLISH_US]));
}

#[test]
fn a_dictionary_for_a_locale_without_patterns_is_refused() {
    let mut layouter = TextLayouter::default();

    let refused = layouter
        .hyphenator_mut()
        .register_dictionary("xx-unknown", &mut [].as_slice());

    assert!(
        matches!(refused, Err(HyphenationError::UnsupportedLocale(ref tag)) if tag == "xx-unknown")
    );
}

#[test]
fn a_word_breaks_at_the_same_letters_in_every_case() {
    let mut hyphenator = hyphenator();
    let mut letters_before = |locale, word: &str| -> Vec<usize> {
        let mut points = Vec::new();
        hyphenator.break_points(Some(locale), word, &mut points);
        points
            .into_iter()
            .map(|at| word.get(..at).expect("a break between letters"))
            .map(|before| before.chars().count())
            .collect()
    };

    for (locale, small, capital) in [
        ("en-US", "understanding", "UNDERSTANDING"),
        // The capital sharp s takes three bytes and the small one two.
        ("de", "großstadtstraße", "GROẞSTADTSTRAẞE"),
        // The lowercase of the dotted capital is two characters.
        ("tr", "istanbulluların", "İSTANBULLULARIN"),
        ("el", "ελληνικος", "ΕΛΛΗΝΙΚΟΣ"),
        // The apostrophe after a word leaves its last sigma a final one.
        ("el", "επιλογής'", "ΕΠΙΛΟΓΉΣ'"),
        ("el", "ενημερiωση", "ΕΝΗΜΕΡİΩΣΗ"),
    ] {
        let points = letters_before(locale, small);

        assert!(!points.is_empty(), "{small}");
        assert_eq!(letters_before(locale, capital), points, "{capital}");
    }
}

#[test]
fn a_word_with_soft_hyphens_breaks_at_them_alone() {
    let mut points = Vec::new();

    hyphenator().break_points(None, "un\u{ad}derstanding", &mut points);

    assert_eq!(points, ["un".len()]);
}

#[test]
fn a_word_too_short_for_its_language_does_not_break() {
    let mut points = Vec::new();
    let mut hyphenator = hyphenator();

    for word in ["", "a", "over"] {
        hyphenator.break_points(None, word, &mut points);
    }

    assert_eq!(points, [0; 0]);
}
