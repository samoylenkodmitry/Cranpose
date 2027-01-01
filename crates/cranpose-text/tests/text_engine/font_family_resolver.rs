use cranpose_text::{FontFamily, FontFamilyResolver, FontRequest, FontStyle, FontWeight, Typeface};

use crate::fonts::{
    DEJAVU, DEJAVU_MONO, DEVANAGARI, DEVANAGARI_VF, NOTO_SANS_LATIN, NOTO_SANS_MERGED, ROBOTO,
    ROBOTO_BOLD, ROBOTO_MEDIUM, TEST_HAN_DESIGN, TEST_HAN_KR, TEST_HAN_PAGE, TEST_HAN_SC, TWEMOJI,
    bytes, typeface,
};

fn request(family: &FontFamily, weight: u16, style: FontStyle) -> FontRequest<'_> {
    FontRequest {
        family,
        weight: FontWeight::new(weight),
        style,
    }
}

fn plain(family: &FontFamily) -> FontRequest<'_> {
    request(family, 400, FontStyle::Normal)
}

// Each run of `text` with the first family name of its typeface.
fn runs<'a>(
    resolver: &FontFamilyResolver,
    text: &'a str,
    request: FontRequest<'_>,
) -> Vec<(&'a str, String)> {
    runs_in(resolver, text, request, None)
}

// `runs` of a text in `language`.
fn runs_in<'a>(
    resolver: &FontFamilyResolver,
    text: &'a str,
    request: FontRequest<'_>,
    language: Option<&str>,
) -> Vec<(&'a str, String)> {
    let mut runs = Vec::new();
    resolver.runs(text, request, language, |range, typeface| {
        runs.push((
            text.get(range).expect("runs end on character boundaries"),
            typeface.family_names()[0].clone(),
        ));
    });
    runs
}

fn registered(family: &FontFamily, weight: u16, style: FontStyle) -> Typeface {
    Typeface::from_registered(family, FontWeight::new(weight), style, bytes(ROBOTO), &[])
        .expect("Roboto reads")
}

#[test]
fn weights_resolve_as_compose_matches_them() {
    let family = FontFamily::Named("Custom".into());
    let resolver = FontFamilyResolver::new(
        [300, 500, 700].map(|weight| registered(&family, weight, FontStyle::Normal)),
    );
    let resolved = |weight| {
        resolver
            .resolve(request(&family, weight, FontStyle::Normal))
            .map(|typeface| typeface.weight().value())
    };

    // Below 400 lighter weights come first, then heavier ones.
    assert_eq!(resolved(350), Some(300));
    assert_eq!(resolved(200), Some(300));
    // From 400 to 500 heavier weights up to 500 come first, then lighter.
    assert_eq!(resolved(450), Some(500));
    assert_eq!(resolved(400), Some(500));
    // Above 500 heavier weights come first, then lighter ones.
    assert_eq!(resolved(600), Some(700));
    assert_eq!(resolved(800), Some(700));
}

#[test]
fn between_400_and_500_lighter_weights_come_before_those_above_500() {
    let family = FontFamily::Named("Custom".into());
    let resolver = FontFamilyResolver::new(
        [300, 600].map(|weight| registered(&family, weight, FontStyle::Normal)),
    );

    let resolved = resolver.resolve(request(&family, 420, FontStyle::Normal));

    assert_eq!(
        resolved.map(|typeface| typeface.weight().value()),
        Some(300)
    );
}

#[test]
fn the_requested_style_wins_over_the_weight() {
    let family = FontFamily::Named("Custom".into());
    let resolver = FontFamilyResolver::new([
        registered(&family, 400, FontStyle::Normal),
        registered(&family, 700, FontStyle::Italic),
    ]);
    let style = |style| {
        resolver
            .resolve(request(&family, 400, style))
            .map(Typeface::style)
    };

    assert_eq!(style(FontStyle::Italic), Some(FontStyle::Italic));
    assert_eq!(style(FontStyle::Normal), Some(FontStyle::Normal));
}

#[test]
fn a_family_without_the_style_still_draws() {
    let family = FontFamily::Named("Custom".into());
    let resolver = FontFamilyResolver::new([registered(&family, 400, FontStyle::Normal)]);

    let resolved = resolver.resolve(request(&family, 700, FontStyle::Italic));

    assert_eq!(resolved.map(Typeface::style), Some(FontStyle::Normal));
}

#[test]
fn a_character_that_the_bold_lacks_comes_from_the_regular_of_its_family() {
    let family = FontFamily::Named("Custom".into());
    let face = |weight, font| {
        let weight = FontWeight::new(weight);
        Typeface::from_registered(&family, weight, FontStyle::Normal, bytes(font), &[])
            .expect("the font reads")
    };
    let resolver = FontFamilyResolver::new([
        typeface(DEJAVU),
        face(700, NOTO_SANS_LATIN),
        face(400, DEVANAGARI),
    ]);
    let mut weights = Vec::new();
    let bold = request(&family, 700, FontStyle::Normal);
    resolver.runs("a\u{915}", bold, None, |range, typeface| {
        weights.push((range, typeface.weight().value()));
    });

    assert_eq!(weights, [(0..1, 700), (1..4, 400)]);
}

#[test]
fn a_variable_font_matches_every_weight_on_its_axis() {
    let fixed = typeface(DEVANAGARI);
    let variable = typeface(DEVANAGARI_VF);
    let (fixed_hash, variable_hash) = (fixed.content_hash(), variable.content_hash());
    let resolver = FontFamilyResolver::new([fixed, variable]);
    let resolved = |weight| {
        resolver
            .resolve(request(&FontFamily::Default, weight, FontStyle::Normal))
            .map(Typeface::content_hash)
    };

    assert_eq!(resolved(400), Some(fixed_hash));
    assert_eq!(resolved(700), Some(variable_hash));
    assert_eq!(resolved(300), Some(variable_hash));
}

#[test]
fn a_named_family_comes_first_and_an_unknown_one_draws_with_the_first() {
    let resolver = FontFamilyResolver::new([
        typeface(DEJAVU),
        typeface(ROBOTO),
        typeface(ROBOTO_MEDIUM),
        typeface(ROBOTO_BOLD),
    ]);
    let family = |family: FontFamily| {
        resolver
            .resolve(plain(&family))
            .map(|typeface| typeface.family_names()[0].clone())
    };

    assert_eq!(
        family(FontFamily::Named("roboto".into())).as_deref(),
        Some("Roboto")
    );
    assert_eq!(
        family(FontFamily::Named("Unknown".into())).as_deref(),
        Some("DejaVu Sans")
    );
    assert_eq!(family(FontFamily::Default).as_deref(), Some("DejaVu Sans"));
    assert_eq!(
        runs(&resolver, "a❤", plain(&FontFamily::Named("Roboto".into()))),
        [("a", "Roboto".into()), ("❤", "DejaVu Sans".into())]
    );
}

#[test]
fn a_registered_generic_family_resolves_to_its_typefaces() {
    let resolver = FontFamilyResolver::new([
        typeface(ROBOTO),
        Typeface::from_registered(
            &FontFamily::Monospace,
            FontWeight::NORMAL,
            FontStyle::Normal,
            bytes(DEJAVU_MONO),
            &[],
        )
        .expect("DejaVu Sans Mono reads"),
    ]);
    let family = |family: FontFamily| {
        resolver
            .resolve(plain(&family))
            .map(|typeface| typeface.family_names()[0].clone())
    };

    assert_eq!(
        family(FontFamily::Monospace).as_deref(),
        Some("DejaVu Sans Mono")
    );
    assert_eq!(family(FontFamily::SansSerif).as_deref(), Some("Roboto"));
}

#[test]
fn text_falls_back_per_character_and_punctuation_and_spaces_stay_with_their_word() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(DEVANAGARI_VF)]);

    assert_eq!(
        runs(&resolver, "Hi नमस्ते, ok", plain(&FontFamily::Default)),
        [
            ("Hi ", "Roboto".into()),
            ("नमस्ते, ", "CranScan UI Devanagari".into()),
            ("ok", "Roboto".into()),
        ]
    );
    assert_eq!(
        runs(&resolver, "plain text", plain(&FontFamily::Default)),
        [("plain text", "Roboto".into())]
    );
}

#[test]
fn a_line_break_keeps_the_run() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(DEVANAGARI_VF)]);

    assert_eq!(
        runs(&resolver, "नम\nस्ते", plain(&FontFamily::Default)),
        [("नम\nस्ते", "CranScan UI Devanagari".into())]
    );
}

#[test]
fn emoji_go_to_color_typefaces_and_text_to_plain_ones() {
    let resolver = FontFamilyResolver::new([typeface(DEJAVU), typeface(TWEMOJI)]);
    let face = |text| runs(&resolver, text, plain(&FontFamily::Default));

    // DejaVu Sans maps both, and comes first.
    assert_eq!(
        face("a😀"),
        [
            ("a", "DejaVu Sans".into()),
            ("😀", "Twemoji Mozilla".into())
        ]
    );
    assert_eq!(face("❤"), [("❤", "DejaVu Sans".into())]);
    assert_eq!(face("❤\u{FE0F}"), [("❤\u{FE0F}", "Twemoji Mozilla".into())]);
    assert_eq!(face("😀\u{FE0E}"), [("😀\u{FE0E}", "DejaVu Sans".into())]);
}

#[test]
fn a_color_typeface_given_first_draws_only_emoji() {
    let resolver = FontFamilyResolver::new([typeface(TWEMOJI), typeface(DEJAVU)]);
    let face = |text| runs(&resolver, text, plain(&FontFamily::Default));

    assert_eq!(face("1"), [("1", "DejaVu Sans".into())]);
    assert_eq!(
        face("1\u{FE0F}\u{20E3}2"),
        [
            ("1\u{FE0F}\u{20E3}", "Twemoji Mozilla".into()),
            ("2", "DejaVu Sans".into())
        ]
    );
}

#[test]
fn typefaces_that_tie_in_one_family_split_the_text_by_coverage() {
    let latin = typeface(NOTO_SANS_LATIN);
    let merged = typeface(NOTO_SANS_MERGED);
    let (latin_hash, merged_hash) = (latin.content_hash(), merged.content_hash());
    let resolver = FontFamilyResolver::new([latin, merged, typeface(DEJAVU)]);
    let mut runs = Vec::new();

    resolver.runs(
        "a❤, b",
        plain(&FontFamily::Default),
        None,
        |range, typeface| {
            runs.push((range, typeface.content_hash()));
        },
    );

    // Both are Noto Sans at 400; only the second maps the heart, and the
    // comma and the space stay with it.
    assert_eq!(
        runs,
        [(0..1, latin_hash), (1..6, merged_hash), (6..7, latin_hash)]
    );
}

const HAN_SC: &str = "Cranpose Test Han SC";
const HAN_JAPANESE: &str = "Cranpose Test Han Design";
const HAN_TRADITIONAL: &str = "Cranpose Test Han Page";

fn han_resolver(first: &str) -> FontFamilyResolver {
    FontFamilyResolver::new([first, TEST_HAN_SC, TEST_HAN_DESIGN, TEST_HAN_PAGE].map(typeface))
}

#[test]
fn han_characters_take_the_typeface_of_their_language() {
    let resolver = han_resolver(ROBOTO);
    for (language, family) in [
        (None, HAN_SC),
        (Some("en-US"), HAN_SC),
        (Some("zh"), HAN_SC),
        (Some("zh-CN"), HAN_SC),
        (Some("zh-Hans-HK"), HAN_SC),
        (Some("ja"), HAN_JAPANESE),
        (Some("ja-JP"), HAN_JAPANESE),
        (Some("zh-TW"), HAN_TRADITIONAL),
        (Some("zh-Hant"), HAN_TRADITIONAL),
        // No font draws the forms of Hong Kong: those of Taiwan are closer.
        (Some("zh-HK"), HAN_TRADITIONAL),
        (Some("yue-Hant-HK"), HAN_TRADITIONAL),
        // No font draws Korean forms.
        (Some("ko"), HAN_SC),
    ] {
        assert_eq!(
            runs_in(&resolver, "a直。あb", plain(&FontFamily::Default), language),
            [
                ("a", "Roboto".to_owned()),
                ("直。あ", family.to_owned()),
                ("b", "Roboto".to_owned())
            ],
            "{language:?}"
        );
    }
}

#[test]
fn a_korean_word_of_hangul_and_hanja_comes_from_one_typeface() {
    let resolver = FontFamilyResolver::new([TEST_HAN_SC, TEST_HAN_KR].map(typeface));
    for (word, language, family) in [
        ("한直骨한", "ko", "Cranpose Test Han KR"),
        ("한", "ko-KR", "Cranpose Test Han KR"),
        ("한直骨한", "zh", HAN_SC),
    ] {
        assert_eq!(
            runs_in(&resolver, word, plain(&FontFamily::Default), Some(language)),
            [(word, family.to_owned())],
            "{language}"
        );
    }
}

#[test]
fn text_of_the_default_family_leaves_a_first_font_with_the_forms_of_another_language() {
    let resolver = han_resolver(TEST_HAN_SC);
    let family_in = |family: &FontFamily, language| {
        runs_in(&resolver, "直 骨", plain(family), Some(language))
            .into_iter()
            .map(|(_, family)| family)
            .collect::<Vec<_>>()
    };

    assert_eq!(family_in(&FontFamily::Default, "ja"), [HAN_JAPANESE]);
    assert_eq!(family_in(&FontFamily::Default, "zh"), [HAN_SC]);
    // A family the text asks for draws all it has.
    let named = FontFamily::Named(HAN_SC.into());
    assert_eq!(family_in(&named, "ja"), [HAN_SC]);
}

// The box of another typeface can have no outline, and the character would
// leave no trace.
#[test]
fn a_character_of_no_typeface_shows_the_box_of_the_texts_own() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO), typeface(DEVANAGARI_VF)]);

    // No typeface here maps the Thai letter.
    assert_eq!(
        runs(&resolver, "न\u{0E01}न", plain(&FontFamily::Default)),
        [
            ("न", "CranScan UI Devanagari".into()),
            ("\u{0E01}", "Roboto".into()),
            ("न", "CranScan UI Devanagari".into())
        ]
    );
    assert_eq!(
        runs(&resolver, "\u{0E01}a", plain(&FontFamily::Default)),
        [("\u{0E01}a", "Roboto".into())]
    );
}

#[test]
fn missing_glyph_handler_runs_only_for_unmapped_characters() {
    use std::sync::Mutex;

    static SEEN: Mutex<Vec<(char, Option<String>)>> = Mutex::new(Vec::new());
    fn record(ch: char, language: Option<&str>) {
        let language = language.map(str::to_owned);
        SEEN.lock().expect("lock").push((ch, language));
    }

    SEEN.lock().expect("lock").clear();
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]).with_missing_glyph_handler(record);

    assert!(!runs(&resolver, "Hello world", plain(&FontFamily::Default)).is_empty());
    assert!(
        SEEN.lock().expect("lock").is_empty(),
        "covered Latin text must not invoke missing_glyph_handler"
    );

    let missing = "A\u{1D400}B";
    for language in [None, Some("zh-Hant")] {
        assert!(!runs_in(&resolver, missing, plain(&FontFamily::Default), language).is_empty());
    }
    assert_eq!(
        SEEN.lock().expect("lock").as_slice(),
        [
            ('\u{1D400}', None),
            ('\u{1D400}', Some("zh-Hant".to_owned()))
        ]
    );
}
