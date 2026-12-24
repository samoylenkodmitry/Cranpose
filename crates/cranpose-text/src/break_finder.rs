// The line break opportunities of UAX #14, tailored to the line break and the
// language of a text. Thai, Lao, Khmer and Burmese, which break between
// dictionary words, need the `southeast-asian-line-breaks` feature.

use std::iter::Peekable;

use icu_locale_core::{LanguageIdentifier, langid};
use icu_segmenter::{
    LineSegmenter, LineSegmenterBorrowed,
    options::{LineBreakOptions, LineBreakStrictness as Strictness},
};

use crate::{
    ascii_breaks::ascii_breaks,
    language_tag::language_code,
    layout_input::LayoutInput,
    line_break::{LineBreakStrictness, WordBreak},
    line_breaker::{BreakKind, BreakOpportunity, hard_break},
    script::has_script,
};

// Whether a Japanese text can break between its phrases alone.
const FINDS_JAPANESE_PHRASES: bool = cfg!(feature = "japanese-phrase-line-breaks");

// Replaces `breaks` with the opportunities of the text of `input` for its
// line break, ascending; the last is the end of the text. ASCII text breaks
// the same whatever the rules and the language, by rules that need no
// segmenter tables.
pub(crate) fn find_breaks(input: &LayoutInput<'_>, breaks: &mut Vec<BreakOpportunity>) {
    if input.text.is_ascii() {
        ascii_breaks(input.text.as_bytes(), breaks);
    } else {
        find_unicode_breaks(input, breaks);
    }
}

// `find_breaks` of a text that is not ASCII alone. Each language breaks by its
// own rules: a finder for each set of them passes over the text once, and each
// span takes the breaks of its own finder.
#[inline(never)]
fn find_unicode_breaks(input: &LayoutInput<'_>, breaks: &mut Vec<BreakOpportunity>) {
    let (text, line_break) = (input.text, input.paragraph.line_break);
    let phrases = line_break.word_break() == WordBreak::Phrase;
    // Text that names no language takes the phrases that its script tells.
    let unnamed = if phrases {
        Tailoring::of_phrases_in(text)
    } else {
        Tailoring::None
    };
    breaks.clear();
    let mut finders = std::array::from_fn::<Option<Finder<_>>, { Tailoring::COUNT }, _>(|_| None);
    for span in input.spans {
        let tailoring = span.language.map_or(unnamed, |language| {
            Tailoring::of_language(language, phrases)
        });
        let finder = finders[tailoring as usize].get_or_insert_with(|| Finder {
            offsets: segmenter(line_break.strictness(), tailoring)
                .segment_str(text)
                .peekable(),
            phrase_starts: tailoring.phrase_starts(text),
        });
        while let Some(offset) = finder.offsets.next_if(|&offset| offset <= span.range.end) {
            if offset > span.range.start
                && let Some(kind) = kind_at((text, offset), tailoring, &finder.phrase_starts)
            {
                breaks.push(BreakOpportunity { offset, kind });
            }
        }
    }
}

// What finds the breaks of a text by the rules of one tailoring.
struct Finder<I: Iterator> {
    // Where the text breaks, ascending.
    offsets: Peekable<I>,
    // Where the phrases of a Japanese text start, ascending.
    phrase_starts: Vec<usize>,
}

// How a line breaks at `offset` of `text`, where UAX #14 lets it; `None`
// after a soft hyphen, where hyphenation alone breaks words.
fn kind_at(
    (text, offset): (&str, usize),
    tailoring: Tailoring,
    phrase_starts: &[usize],
) -> Option<BreakKind> {
    const SOFT_HYPHEN: char = '\u{ad}';
    let (before, after) = text.split_at_checked(offset)?;
    let last = before.chars().next_back()?;
    if hard_break(last) {
        return Some(BreakKind::Hard);
    }
    if last == SOFT_HYPHEN && !after.is_empty() {
        return None;
    }
    let inside_phrase = match tailoring {
        Tailoring::None | Tailoring::Japanese => false,
        Tailoring::KoreanWords => is_korean_letter(last) && after.starts_with(is_korean_letter),
        Tailoring::JapanesePhrases => {
            FINDS_JAPANESE_PHRASES
                && is_japanese_letter(last)
                && after.starts_with(is_japanese_letter)
                && phrase_starts.binary_search(&offset).is_err()
        }
    };
    Some(if inside_phrase {
        BreakKind::InsidePhrase
    } else {
        BreakKind::Soft
    })
}

// What the language of a text changes in its breaks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tailoring {
    None,
    // Chinese too, which breaks by the same rules.
    Japanese,
    // Between Japanese phrases.
    JapanesePhrases,
    // Between Korean words.
    KoreanWords,
}

impl Tailoring {
    const COUNT: usize = Self::KoreanWords as usize + 1;

    fn of_language(tag: &str, phrases: bool) -> Self {
        match language_code(tag).as_ref() {
            Some(b"ja") if phrases && FINDS_JAPANESE_PHRASES => Self::JapanesePhrases,
            Some(b"ja" | b"zh") => Self::Japanese,
            Some(b"ko") if phrases => Self::KoreanWords,
            _ => Self::None,
        }
    }

    fn of_phrases_in(text: &str) -> Self {
        text.chars()
            .find_map(|ch| match ch {
                '\u{1100}'..='\u{11FF}' | '\u{AC00}'..='\u{D7AF}' => Some(Self::KoreanWords),
                '\u{3041}'..='\u{30FF}' if FINDS_JAPANESE_PHRASES => Some(Self::JapanesePhrases),
                _ => None,
            })
            .unwrap_or(Self::None)
    }

    // Where the phrases of a Japanese `text` start, ascending.
    fn phrase_starts(self, _text: &str) -> Vec<usize> {
        match self {
            #[cfg(feature = "japanese-phrase-line-breaks")]
            Self::JapanesePhrases => celesta_budoux::Parser::japanese().parse_boundaries(_text),
            _ => Vec::new(),
        }
    }
}

// What a Korean word holds: letters of any script and digits.
fn is_korean_letter(ch: char) -> bool {
    matches!(ch, '0'..='9' | '\u{FF10}'..='\u{FF19}') || has_script(ch)
}

// Kana and the characters Japanese shares with Chinese.
fn is_japanese_letter(ch: char) -> bool {
    matches!(
        ch,
        '\u{3005}'..='\u{3007}'
            | '\u{3041}'..='\u{30FF}'
            | '\u{31F0}'..='\u{31FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF66}'..='\u{FF9F}'
            | '\u{20000}'..='\u{3FFFF}'
    )
}

fn segmenter(
    strictness: LineBreakStrictness,
    tailoring: Tailoring,
) -> LineSegmenterBorrowed<'static> {
    static JAPANESE: LanguageIdentifier = langid!("ja");
    let mut options = LineBreakOptions::default();
    options.strictness = Some(match strictness {
        LineBreakStrictness::Strict => Strictness::Strict,
        LineBreakStrictness::Loose => Strictness::Loose,
        LineBreakStrictness::Normal
        | LineBreakStrictness::Default
        | LineBreakStrictness::Unspecified => Strictness::Normal,
    });
    if matches!(tailoring, Tailoring::Japanese | Tailoring::JapanesePhrases) {
        options.content_locale = Some(&JAPANESE);
    }
    #[cfg(feature = "southeast-asian-line-breaks")]
    let segmenter = LineSegmenter::new_dictionary(options);
    #[cfg(not(feature = "southeast-asian-line-breaks"))]
    let segmenter = LineSegmenter::new_for_non_complex_scripts(options);
    segmenter
}
