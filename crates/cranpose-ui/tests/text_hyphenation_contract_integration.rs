#[cfg(feature = "text-hyphenation")]
use cranpose_ui::text::{HyphenationDictionary, hyphenation_dictionaries};
use cranpose_ui::{
    AppContext, ParagraphStyle, TextLayoutOptions, TextOverflow, TextStyle, prepare_text_layout,
    text::{AnnotatedString, Hyphens, LocaleList},
};

use crate::text_contract::{CHAR_WIDTH, contract_style, layout_lines};

#[cfg(feature = "text-hyphenation")]
const DICTIONARIES: &[HyphenationDictionary] = &[hyphenation_dictionaries::ENGLISH_US];

// English text with `Hyphens.Auto`.
fn hyphenated_style() -> TextStyle {
    let base = contract_style();
    TextStyle {
        span_style: cranpose_ui::SpanStyle {
            locale_list: Some(LocaleList::new(vec!["en-US".to_owned()])),
            ..base.span_style
        },
        paragraph_style: ParagraphStyle {
            hyphens: Hyphens::Auto,
            ..base.paragraph_style
        },
    }
}

// The lines of `word` in English with `Hyphens.Auto`, eight characters wide.
fn hyphenated_lines(word: &str) -> Vec<String> {
    let options = TextLayoutOptions {
        overflow: TextOverflow::Clip,
        soft_wrap: true,
        max_lines: usize::MAX,
        min_lines: 1,
    };
    AppContext::new().enter(|| {
        #[cfg(feature = "text-hyphenation")]
        cranpose_ui::text::set_hyphenation_dictionaries(DICTIONARIES);
        layout_lines(&prepare_text_layout(
            &AnnotatedString::from(word),
            &hyphenated_style(),
            options,
            Some(8.0 * CHAR_WIDTH),
        ))
    })
}

#[cfg(feature = "text-hyphenation")]
#[test]
fn a_word_too_long_for_a_line_breaks_where_its_language_hyphenates() {
    assert_eq!(
        hyphenated_lines("Transformation"),
        ["Trans", "forma", "tion"]
    );
}

#[cfg(not(feature = "text-hyphenation"))]
#[test]
fn a_word_too_long_for_a_line_breaks_between_characters_without_dictionaries() {
    assert_eq!(hyphenated_lines("Abcdefghijklmn"), ["Abcdefgh", "ijklmn"]);
}

#[cfg(feature = "text-hyphenation")]
#[test]
fn text_laid_out_before_an_app_names_its_languages_hyphenates_after() {
    let context = AppContext::new();
    let style = hyphenated_style();
    let lines = || {
        context.enter(|| {
            layout_lines(&prepare_text_layout(
                &AnnotatedString::from("Transformation"),
                &style,
                TextLayoutOptions::default(),
                Some(8.0 * CHAR_WIDTH),
            ))
        })
    };

    let before = lines();
    context.enter(|| cranpose_ui::text::set_hyphenation_dictionaries(DICTIONARIES));
    let after = lines();

    assert_eq!(before.len(), 2);
    assert_eq!(after, ["Trans", "forma", "tion"]);
}
