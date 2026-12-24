use std::ops::Range;

use crate::{
    glyph_scratch::GlyphScratch,
    hyphenator::Hyphenator,
    language_tag::language_code,
    layout_input::LayoutInput,
    line_balancer::hyphen_penalty,
    line_breaker::{BreakKind, BreakOpportunity, BrokenLine, LineEnd, WrapWidths, visible_end},
    paragraph_measures::ParagraphMeasures,
    shaped_item::{ShapedItem, hyphen, item_at, shape_inserted},
    shaper::Shaper,
    shaping_span::ShapingSpan,
    typeface::Typeface,
};

// The break opportunities of a text whose words may end a line with a
// hyphen, and the dictionaries that tell where. Keeps its storage from one
// text to the next.
#[derive(Default)]
pub(crate) struct HyphenBreaks {
    hyphenator: Hyphenator,
    breaks: Vec<BreakOpportunity>,
    points: Vec<usize>,
    // Where a line that starts shows the hyphen before it again, ascending,
    // and how wide.
    repeated: Vec<(usize, f32)>,
}

const SOFT_HYPHEN: char = '\u{ad}';
const MIDDLE_DOT: char = '\u{b7}';

impl HyphenBreaks {
    pub(crate) fn hyphenator_mut(&mut self) -> &mut Hyphenator {
        &mut self.hyphenator
    }

    // The break opportunities of `measures` with the hyphenation points of
    // the words a line of the finite widths `wrap` may break inside: every
    // word for even breaking, and for greedy breaking the words wider than a
    // line, the only ones it hyphenates. `shaped` holds the items of the
    // text and their typefaces; `shaping` shapes the hyphens.
    pub(crate) fn hyphenate(
        &mut self,
        input: &LayoutInput<'_>,
        wrap: WrapWidths,
        measures: &ParagraphMeasures,
        shaped: (&[ShapedItem], &[Typeface]),
        shaping: (&mut Shaper, &mut GlyphScratch),
    ) -> (&[BreakOpportunity], &[(usize, f32)]) {
        let wider_than = if input.paragraph.line_break.evens_lines() {
            f32::NEG_INFINITY
        } else {
            wrap.width - wrap.first_indent.max(wrap.rest_indent)
        };
        let (shaper, glyphs) = shaping;
        let mut hyphenated = HyphenatedText {
            input,
            measures,
            items: shaped.0,
            faces: shaped.1,
            shaper,
            glyphs,
            penalty_per_size: hyphen_penalty(input, wrap),
            hyphen_width: None,
        };
        self.breaks.clear();
        self.repeated.clear();
        let repeats = input.spans.iter().any(repeats_hyphens);
        let mut word_start = 0;
        for &opportunity in &measures.breaks {
            let word_end = visible_end(input.text, word_start, opportunity.offset);
            if measures.widths.width(word_start, word_end) > wider_than {
                self.hyphenate_word(&mut hyphenated, word_start..word_end);
            }
            self.breaks.push(opportunity);
            word_start = opportunity.offset;
            if repeats && hyphenated.repeats_hyphen_at(word_start) {
                let hyphen = hyphenated.hyphen_width(item_at(shaped.0, word_start));
                self.repeated.push((word_start, hyphen));
            }
        }
        (&self.breaks, &self.repeated)
    }

    // Marks the lines of a text just hyphenated after which the next line
    // starts with their hyphen again.
    pub(crate) fn repeat_hyphens(&self, lines: &mut [BrokenLine]) {
        if self.repeated.is_empty() {
            return;
        }
        for line in lines {
            let end = line.text.end;
            let repeated = self.repeated.binary_search_by_key(&end, |&(at, _)| at);
            if repeated.is_ok() {
                line.end = LineEnd::HyphenAtNextLine;
            }
        }
    }

    // Adds the hyphenation points of the letters of `word`, without the
    // punctuation around them, that fall between clusters, each with the
    // width of its hyphen.
    fn hyphenate_word(&mut self, hyphenated: &mut HyphenatedText<'_>, word: Range<usize>) {
        let (input, items) = (hyphenated.input, hyphenated.items);
        let Some(text) = input.text.get(word.clone()) else {
            return;
        };
        let letters = text.trim_start_matches(|ch: char| !ch.is_alphabetic());
        let start = word.start + (text.len() - letters.len());
        let letters = letters.trim_end_matches(|ch: char| !ch.is_alphabetic());
        let Some(first) = items.get(item_at(items, start)) else {
            return;
        };
        // No language of right to left text has patterns, but it may hold
        // soft hyphens.
        if letters.is_empty() || (first.level.is_rtl() && !letters.contains(SOFT_HYPHEN)) {
            return;
        }
        self.points.clear();
        let language = input.spans[first.span].language;
        let middle_dots =
            letters.contains(MIDDLE_DOT) && language.and_then(language_code) == Some(*b"ca");
        if middle_dots {
            self.points.extend(double_ls(letters));
        } else {
            self.hyphenator
                .break_points(language, letters, &mut self.points);
        }
        for &point in &self.points {
            // A line keeps the soft hyphen it ends at.
            let soft = letters
                .get(point..)
                .is_some_and(|rest| rest.starts_with(SOFT_HYPHEN));
            let at = start + point + if soft { SOFT_HYPHEN.len_utf8() } else { 0 };
            if hyphenated
                .measures
                .widths
                .next_boundary(at.saturating_sub(1))
                != Some(at)
            {
                continue;
            }
            let index = item_at(items, at.saturating_sub(1));
            let item = &items[index];
            let (end, width) = if middle_dots {
                let dot = hyphenated
                    .measures
                    .widths
                    .width(at - MIDDLE_DOT.len_utf8(), at);
                (
                    LineEnd::HyphenForMiddleDot,
                    hyphenated.hyphen_width(index) - dot,
                )
            } else if item.script.hyphenates_without_hyphens() {
                (LineEnd::Plain, 0.0)
            } else {
                (LineEnd::Hyphen, hyphenated.hyphen_width(index))
            };
            self.breaks.push(BreakOpportunity {
                offset: at,
                kind: BreakKind::InsideWord {
                    end,
                    width,
                    penalty: hyphenated.penalty_per_size * input.spans[item.span].size,
                },
            });
        }
    }
}

// Whether the language of `span` writes a hyphen that a line ends at again
// at the start of the next line.
fn repeats_hyphens(span: &ShapingSpan<'_>) -> bool {
    span.language
        .and_then(language_code)
        .is_some_and(|code| matches!(&code, b"pl" | b"sl"))
}

// Where a Catalan `word` breaks between the letters of `l·l`: after the dot.
fn double_ls(word: &str) -> impl Iterator<Item = usize> + '_ {
    word.match_indices(MIDDLE_DOT)
        .filter(|&(at, dot)| {
            let around = (word.get(..at), word.get(at + dot.len()..));
            matches!(around, (Some(before), Some(after))
                if before.ends_with('l') && after.starts_with('l')
                    || before.ends_with('L') && after.starts_with('L'))
        })
        .map(|(at, dot)| at + dot.len())
}

// The text being hyphenated, what shapes its hyphens, and Android's penalty
// for one per pixel of its font size.
struct HyphenatedText<'a> {
    input: &'a LayoutInput<'a>,
    measures: &'a ParagraphMeasures,
    items: &'a [ShapedItem],
    faces: &'a [Typeface],
    shaper: &'a mut Shaper,
    glyphs: &'a mut GlyphScratch,
    penalty_per_size: f32,
    // The item whose hyphen was measured last, with its width: most words
    // of a text share an item.
    hyphen_width: Option<(usize, f32)>,
}

impl HyphenatedText<'_> {
    // Whether a line that starts at `offset` shows the hyphen before it
    // again: one between the letters of a word in a language that asks.
    fn repeats_hyphen_at(&self, offset: usize) -> bool {
        let Some((before, after)) = self.input.text.split_at_checked(offset) else {
            return false;
        };
        let mut before = before.chars().rev();
        matches!(before.next(), Some('-' | '\u{2010}'))
            && before.next().is_some_and(char::is_alphabetic)
            && after.starts_with(char::is_alphabetic)
            && self
                .items
                .get(item_at(self.items, offset))
                .is_some_and(|item| repeats_hyphens(&self.input.spans[item.span]))
    }

    // The width of a hyphen in the typeface and settings of item `index`.
    fn hyphen_width(&mut self, index: usize) -> f32 {
        if let Some((known, width)) = self.hyphen_width
            && known == index
        {
            return width;
        }
        let item = &self.items[index];
        let face = &self.faces[item.face];
        let shaped = self.glyphs.len();
        let text = hyphen(face, item.script);
        let item = item.inserted(text, face);
        let width = shape_inserted(self.shaper, self.input, &item, text, self.glyphs);
        self.glyphs.truncate(shaped);
        self.hyphen_width = Some((index, width));
        width
    }
}
