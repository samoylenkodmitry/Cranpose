use std::ops::Range;

use crate::{
    glyph_scratch::GlyphScratch,
    hyphenator::Hyphenator,
    layout_input::LayoutInput,
    line_breaker::{BreakKind, BreakOpportunity, WrapWidths, visible_end},
    paragraph::{LineBreak, TextAlign},
    paragraph_measures::ParagraphMeasures,
    shaped_item::{ShapedItem, hyphen, item_at, shape_inserted},
    shaper::Shaper,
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
}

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
    ) -> &[BreakOpportunity] {
        let first = wrap.width - wrap.first_indent;
        let wider_than = match input.paragraph.line_break {
            LineBreak::Paragraph | LineBreak::Heading => f32::NEG_INFINITY,
            LineBreak::Simple | LineBreak::Unspecified => first.min(wrap.width - wrap.rest_indent),
        };
        // Android's penalty for a hyphen in even breaking: half the font size
        // times the line width, a quarter of it in justified text.
        let justified = if input.paragraph.text_align == TextAlign::Justify {
            0.25
        } else {
            1.0
        };
        let (shaper, glyphs) = shaping;
        let mut hyphenated = HyphenatedText {
            input,
            measures,
            items: shaped.0,
            faces: shaped.1,
            shaper,
            glyphs,
            penalty_per_size: 0.5 * first * justified,
            hyphen_width: None,
        };
        self.breaks.clear();
        let mut word_start = 0;
        for &opportunity in &measures.breaks {
            let word_end = visible_end(input.text, word_start, opportunity.offset);
            if measures.widths.width(word_start, word_end) > wider_than {
                self.hyphenate_word(&mut hyphenated, word_start..word_end);
            }
            self.breaks.push(opportunity);
            word_start = opportunity.offset;
        }
        &self.breaks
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
        if letters.is_empty() || first.level.is_rtl() {
            return;
        }
        self.points.clear();
        self.hyphenator
            .break_points(input.spans[first.span].language, letters, &mut self.points);
        for &point in &self.points {
            let at = start + point;
            if hyphenated
                .measures
                .widths
                .next_boundary(at.saturating_sub(1))
                != Some(at)
            {
                continue;
            }
            let index = item_at(items, at.saturating_sub(1));
            let width = hyphenated.hyphen_width(index);
            self.breaks.push(BreakOpportunity {
                offset: at,
                kind: BreakKind::Hyphen {
                    width,
                    penalty: hyphenated.penalty_per_size * input.spans[items[index].span].size,
                },
            });
        }
    }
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
        let text = hyphen(face);
        let item = item.inserted(text, face);
        let width = shape_inserted(self.shaper, self.input, &item, text, self.glyphs);
        self.glyphs.truncate(shaped);
        self.hyphen_width = Some((index, width));
        width
    }
}
