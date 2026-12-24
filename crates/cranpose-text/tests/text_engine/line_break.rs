use cranpose_text::{
    FontFamily, FontFamilyResolver, LayoutInput, LineBreak, LineBreakStrategy, LineBreakStrictness,
    ParagraphLengths, ParagraphStyle, TextLayout, TextLayoutOptions, TextLayouter, WordBreak,
};

use crate::fonts::{ROBOTO, TEST_MONO, lay_out, line_texts, span, typeface};

fn layout(
    resolver: &FontFamilyResolver,
    text: &str,
    line_break: LineBreak,
    width: f32,
) -> TextLayout {
    let paragraph = ParagraphStyle {
        line_break,
        ..ParagraphStyle::default()
    };
    lay_out(
        resolver,
        text,
        &paragraph,
        width,
        TextLayoutOptions::default(),
    )
}

fn widths(laid: &TextLayout) -> Vec<f32> {
    (0..laid.line_count())
        .map(|line| laid.line_right(line) - laid.line_left(line))
        .collect()
}

fn spread(widths: &[f32]) -> f32 {
    let longest = widths.iter().copied().fold(f32::MIN, f32::max);
    let shortest = widths.iter().copied().fold(f32::MAX, f32::min);
    longest - shortest
}

fn text_of(laid: &TextLayout, text: &str) -> String {
    line_texts(laid, text).concat()
}

const WORDS: &str = "aaa bbb ccc ddd eee fff ggg";

#[test]
fn a_heading_evens_out_its_lines_where_greedy_leaves_one_short() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let six = layout(
        &resolver,
        "aaa bbb ccc ddd eee fff",
        LineBreak::SIMPLE,
        f32::INFINITY,
    )
    .width();

    let greedy = layout(&resolver, WORDS, LineBreak::SIMPLE, six + 1.0);
    let heading = layout(&resolver, WORDS, LineBreak::HEADING, six + 1.0);

    assert_eq!(greedy.line_count(), 2);
    assert_eq!(heading.line_count(), 2);
    assert!(
        spread(&widths(&heading)) < spread(&widths(&greedy)),
        "{:?} {:?}",
        widths(&heading),
        widths(&greedy)
    );
    assert_eq!(text_of(&heading, WORDS), WORDS);
}

#[test]
fn a_paragraph_fills_its_lines_before_the_last_more_evenly_than_greedy() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let text = "I am a fox the quick brown fox jumps over the lazy dogs again";
    let width = layout(
        &resolver,
        "the quick brown fox",
        LineBreak::SIMPLE,
        f32::INFINITY,
    )
    .width()
        + 1.0;

    let greedy = layout(&resolver, text, LineBreak::SIMPLE, width);
    let paragraph = layout(&resolver, text, LineBreak::PARAGRAPH, width);

    let all_but_last = |laid: &TextLayout| {
        let mut widths = widths(laid);
        widths.pop();
        widths
    };
    assert!(paragraph.line_count() >= 3);
    assert!(spread(&all_but_last(&paragraph)) <= spread(&all_but_last(&greedy)));
    assert!(widths(&paragraph).iter().all(|&line| line <= width));
    assert_eq!(text_of(&paragraph, text), text);
}

#[test]
fn a_word_wider_than_the_line_breaks_greedily_under_even_breaking() {
    let resolver = FontFamilyResolver::new([typeface(ROBOTO)]);
    let text = "a Pneumonoultramicroscopic b\nc d";
    let width = layout(&resolver, "Pneum", LineBreak::SIMPLE, f32::INFINITY).width();

    for line_break in [LineBreak::PARAGRAPH, LineBreak::HEADING] {
        let laid = layout(&resolver, text, line_break, width);
        assert!(laid.line_count() > 4);
        assert_eq!(text_of(&laid, text), text, "{line_break:?}");
    }
}

// The lines of `text` in `language`, `chars` characters wide in a font whose
// characters are all as wide.
fn lines_in<'a>(
    text: &'a str,
    language: Option<&str>,
    line_break: LineBreak,
    chars: f32,
) -> Vec<&'a str> {
    let resolver = FontFamilyResolver::new([typeface(TEST_MONO)]);
    let family = FontFamily::Default;
    let mut spans = [span(0..text.len(), &family, 400)];
    spans[0].language = language;
    let paragraph = ParagraphStyle {
        line_break,
        ..ParagraphStyle::default()
    };
    let laid = TextLayouter::default().layout(
        &LayoutInput {
            text,
            spans: &spans,
            placeholders: None,
            paragraph: &paragraph,
            lengths: ParagraphLengths::default(),
            min_width: 0.0,
            max_width: chars * 9.6 + 0.01,
            options: TextLayoutOptions::default(),
        },
        &resolver,
    );
    line_texts(&laid, text)
}

const fn filling(strictness: LineBreakStrictness, word_break: WordBreak) -> LineBreak {
    LineBreak::new(LineBreakStrategy::Simple, strictness, word_break)
}

const PHRASES: LineBreak = filling(LineBreakStrictness::Loose, WordBreak::Phrase);

#[test]
fn korean_breaks_between_syllables_and_with_phrases_between_words() {
    let text = "안녕하세요 세계 여러분";

    for language in [None, Some("ko-KR")] {
        assert_eq!(
            lines_in(text, language, LineBreak::SIMPLE, 7.0),
            ["안녕하세요 세", "계 여러분"],
            "{language:?}"
        );
        for line_break in [PHRASES, LineBreak::HEADING] {
            assert_eq!(
                lines_in(text, language, line_break, 7.0),
                ["안녕하세요 ", "세계 여러분"],
                "{language:?} {line_break:?}"
            );
        }
    }
    assert_eq!(
        lines_in(text, Some("ja"), PHRASES, 7.0),
        ["안녕하세요 세", "계 여러분"]
    );
}

#[test]
fn a_phrase_wider_than_its_line_breaks_where_the_rules_let_words_break() {
    let text = "가나다라. 마바";

    for line_break in [PHRASES, LineBreak::HEADING] {
        assert_eq!(
            lines_in(text, None, line_break, 4.0),
            ["가나다", "라. ", "마바"],
            "{line_break:?}"
        );
    }
}

#[test]
fn strictness_tells_whether_a_line_starts_with_a_small_kana() {
    let text = "ああああぁああ";
    let first_line = |strictness| {
        let line_break = filling(strictness, WordBreak::Default);
        lines_in(text, Some("ja"), line_break, 4.0)[0]
    };

    assert_eq!(first_line(LineBreakStrictness::Strict), "あああ");
    for looser in [
        LineBreakStrictness::Unspecified,
        LineBreakStrictness::Default,
        LineBreakStrictness::Normal,
        LineBreakStrictness::Loose,
    ] {
        assert_eq!(first_line(looser), "ああああ", "{looser:?}");
    }
}

#[test]
fn a_japanese_line_starts_with_a_wave_dash_as_lines_in_other_languages_do_not() {
    let text = "ああああ〜ああ";
    let first_line = |language| lines_in(text, language, LineBreak::SIMPLE, 4.0)[0];

    assert_eq!(first_line(Some("ja")), "ああああ");
    assert_eq!(first_line(Some("zh-Hant")), "ああああ");
    assert_eq!(first_line(Some("ko")), "あああ");
    assert_eq!(first_line(None), "あああ");
}

#[test]
fn each_language_of_a_text_breaks_by_its_own_rules() {
    let text = "ああああ〜いいいい〜うううううう〜え";
    let resolver = FontFamilyResolver::new([typeface(TEST_MONO)]);
    let family = FontFamily::Default;
    let part = |first| text.find(first).expect("the start of a part");
    let (second, third) = (part('い'), part('う'));
    let mut spans =
        [0..second, second..third, third..text.len()].map(|range| span(range, &family, 400));
    spans[0].language = Some("ja");
    spans[2].language = Some("ja");
    let paragraph = ParagraphStyle::default();

    let laid = TextLayouter::default().layout(
        &LayoutInput {
            text,
            spans: &spans,
            placeholders: None,
            paragraph: &paragraph,
            lengths: ParagraphLengths::default(),
            min_width: 0.0,
            max_width: 4.0 * 9.6 + 0.01,
            options: TextLayoutOptions::default(),
        },
        &resolver,
    );

    assert_eq!(
        line_texts(&laid, text),
        ["ああああ", "〜いいい", "い〜うう", "うううう", "〜え"]
    );
}

#[cfg(feature = "japanese-phrase-line-breaks")]
#[test]
fn japanese_line_breaks_with_phrases_fall_between_phrases() {
    let text = "使命は、世界中の情報を整理し、使えるように";

    for language in [None, Some("ja")] {
        assert_eq!(
            lines_in(text, language, PHRASES, 9.0),
            ["使命は、世界中の", "情報を整理し、", "使えるように"],
            "{language:?}"
        );
    }
    assert_eq!(
        lines_in(text, None, LineBreak::SIMPLE, 9.0)[0],
        "使命は、世界中の情"
    );
}

#[test]
fn a_line_break_no_style_states_takes_the_fallback() {
    let value = LineBreak::UNSPECIFIED.take_or_else(|| LineBreak::SIMPLE);
    assert_eq!(value, LineBreak::SIMPLE);
    assert!(LineBreak::SIMPLE.is_specified());
}
