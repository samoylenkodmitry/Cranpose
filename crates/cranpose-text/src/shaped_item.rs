use std::ops::Range;

use crate::{
    advance_scale::{AdvanceScale, letter_spacing, round_advances},
    bidi_level::BidiLevel,
    glyph_ink::InkReach,
    itemizer::TextItem,
    layout_input::LayoutInput,
    script::Script,
    shaped_glyphs::{ShapedGlyph, ShapedGlyphs},
    shaper::Shaper,
    shaping_span::ShapingSpan,
    typeface::Typeface,
};

// An item of a paragraph shaped once for the paragraph, and the pieces its
// lines take of it.
#[derive(Clone, Debug)]
pub(crate) struct ShapedItem {
    pub(crate) text: Range<usize>,
    pub(crate) glyphs: Range<usize>,
    pub(crate) face: usize,
    pub(crate) span: usize,
    pub(crate) level: BidiLevel,
    pub(crate) paragraph_level: BidiLevel,
    pub(crate) script: Script,
    // Extra width of each of its clusters.
    pub(crate) spacing: f32,
}

impl ShapedItem {
    // The item that shapes `text`, which the layout draws after this item's
    // text in `face`, its typeface.
    pub(crate) fn inserted<'a>(&self, text: &str, face: &'a Typeface) -> TextItem<'a> {
        TextItem {
            range: 0..text.len(),
            level: self.level,
            paragraph_level: self.paragraph_level,
            script: self.script,
            typeface: face,
            span: self.span,
        }
    }
}

// The part of an item inside one line, at one bidi level, or an ellipsis.
#[derive(Clone, Debug)]
pub(crate) struct Piece {
    pub(crate) text: Range<usize>,
    pub(crate) glyphs: Range<usize>,
    pub(crate) face: usize,
    pub(crate) advances: AdvanceScale,
    pub(crate) spacing: f32,
    pub(crate) baseline_shift: f32,
    pub(crate) level: BidiLevel,
    pub(crate) width: f32,
}

// Shapes `item` of `text` in its span of `input` with `context` around it,
// adding its glyphs to `glyphs`, their advances rounded as `input` asks.
pub(crate) fn shape_item(
    shaper: &mut Shaper,
    input: &LayoutInput<'_>,
    item: &TextItem<'_>,
    (text, context): (&str, Range<usize>),
    glyphs: &mut ShapedGlyphs,
) {
    let start = glyphs.len();
    let span = &input.spans[item.span];
    let moved = shaper.shape_run(text, item, span, context, glyphs);
    if input.lengths.advances.rounds_glyphs() {
        let font = shaper.font(item.typeface, span);
        // A feature the text asks for can move the glyphs by a space too.
        let space = item.typeface.space().filter(|_| span.features.is_empty());
        let scale = AdvanceScale::of(input, item.span, item.typeface);
        let glyphs = &mut glyphs.glyphs_mut()[start..];
        round_advances((input, span.size), (font, moved), scale, space, glyphs);
    }
}

// The index of the item that holds `offset`.
pub(crate) fn item_at(items: &[ShapedItem], offset: usize) -> usize {
    items.partition_point(|item| item.text.end <= offset)
}

// The hyphen Android draws after a hyphenated line of `script` in `face`: the
// script's own or U+2010, or the hyphen-minus in a face without them.
pub(crate) fn hyphen(face: &Typeface, script: Script) -> &'static str {
    if let Some(own) = script.own_hyphen()
        && own.chars().all(|ch| face.covers(ch))
    {
        return own;
    }
    if face.covers('\u{2010}') {
        "\u{2010}"
    } else {
        "-"
    }
}

// Shapes `inserted`, text the layout draws that the text does not hold,
// such as an ellipsis or a hyphen, as `item` says, appending its glyphs to
// `glyphs`; returns its width.
pub(crate) fn shape_inserted(
    shaper: &mut Shaper,
    input: &LayoutInput<'_>,
    item: &TextItem<'_>,
    inserted: &str,
    glyphs: &mut ShapedGlyphs,
) -> f32 {
    let start = glyphs.len();
    shape_item(shaper, input, item, (inserted, 0..inserted.len()), glyphs);
    let scale = AdvanceScale::of(input, item.span, item.typeface);
    spaced_width(&glyphs[start..], scale, 0.0)
}

// Gives the glyphs of an ellipsis or a hyphen the text offset it stands at.
pub(crate) fn set_cluster(glyphs: &mut [ShapedGlyph], offset: usize) {
    let cluster = u32::try_from(offset).unwrap_or(u32::MAX);
    for glyph in glyphs {
        glyph.cluster = cluster;
    }
}

// The glyphs of `sub` of `item` inside `part` of a line, among `glyphs` in
// `faces`: a slice of the item's glyphs, or `sub` shaped again with the text
// of `context` alone around it, added to `glyphs`, when the item's shapes
// change across an edge of `part` inside it.
pub(crate) fn part_glyphs(
    shaper: &mut Shaper,
    input: &LayoutInput<'_>,
    item: &ShapedItem,
    sub: Range<usize>,
    (part, context): (Range<usize>, &Range<usize>),
    faces: &[Typeface],
    glyphs: &mut ShapedGlyphs,
) -> Range<usize> {
    let own = &glyphs[item.glyphs.clone()];
    let cut_unsafe = |cut: usize| {
        let at = cluster_index(own, cut, item.level);
        own.get(at)
            .is_none_or(|glyph| glyph.unsafe_to_break() || glyph.text_offset() != cut)
    };
    let cut_inside =
        (sub.start == part.start && part.start > item.text.start && cut_unsafe(part.start))
            || (sub.end == part.end && part.end < item.text.end && cut_unsafe(part.end));
    if !cut_inside {
        let rtl = item.level.is_rtl();
        // How many of the item's glyphs are of the text before `offset`: most
        // lines start or end where an item does, which needs no search.
        let before = |offset: usize| {
            if offset <= item.text.start {
                0
            } else if offset >= item.text.end {
                own.len()
            } else if rtl {
                own.len() - own.partition_point(|glyph| glyph.text_offset() >= offset)
            } else {
                own.partition_point(|glyph| glyph.text_offset() < offset)
            }
        };
        let (first, last) = (before(sub.start), before(sub.end));
        let Range { start, end } = item.glyphs;
        return if rtl {
            end - last..end - first
        } else {
            start + first..start + last
        };
    }
    let start = glyphs.len();
    let reshaped = TextItem {
        range: sub,
        level: item.level,
        paragraph_level: item.paragraph_level,
        script: item.script,
        typeface: &faces[item.face],
        span: item.span,
    };
    shape_item(
        shaper,
        input,
        &reshaped,
        (input.text, context.clone()),
        glyphs,
    );
    start..glyphs.len()
}

// The index of `face` in `faces`, added when missing.
#[inline]
pub(crate) fn face_index(
    faces: &mut crate::small_one::SmallOneWord<Typeface>,
    face: &Typeface,
) -> usize {
    faces
        .iter()
        .position(|known| known.same(face))
        .unwrap_or_else(|| {
            faces.push(face.clone());
            faces.len() - 1
        })
}

// The width of `glyphs` at `scale`, each of their clusters `spacing` wider.
pub(crate) fn spaced_width(glyphs: &[ShapedGlyph], scale: AdvanceScale, spacing: f32) -> f32 {
    let width = glyphs
        .iter()
        .fold(0.0, |width, glyph| width + scale.pixels(glyph.advance));
    // Most text has no spacing, which adds nothing whatever the clusters.
    if spacing == 0.0 {
        return width;
    }
    let starts = glyphs
        .windows(2)
        .filter(|pair| pair[0].cluster != pair[1].cluster)
        .count()
        + usize::from(!glyphs.is_empty());
    width + spacing * f32::from(u16::try_from(starts).unwrap_or(u16::MAX))
}

// Pixels per design unit of `face` at the size of `span`.
pub(crate) fn scale(span: &ShapingSpan<'_>, face: &Typeface) -> f32 {
    span.size / f32::from(face.units_per_em())
}

// The index of the first glyph of the cluster at `offset` in an item's
// glyphs, which run right to left at an odd `level`.
pub(crate) fn cluster_index(glyphs: &[ShapedGlyph], offset: usize, level: BidiLevel) -> usize {
    if level.is_rtl() {
        glyphs.partition_point(|glyph| glyph.text_offset() > offset)
    } else {
        glyphs.partition_point(|glyph| glyph.text_offset() < offset)
    }
}

#[inline]
pub(crate) fn push_item_record(
    items: &mut Vec<ShapedItem>,
    glyphs: &ShapedGlyphs,
    faces: &mut crate::small_one::SmallOneWord<Typeface>,
    input: &LayoutInput<'_>,
    item: &TextItem<'_>,
    start: usize,
) -> f32 {
    let spacing = if item.script.takes_letter_spacing() {
        let span = &input.spans[item.span];
        let asked = span.letter_spacing;
        let spacing = asked.unwrap_or_else(|| item.typeface.tracking(span.size));
        letter_spacing(input, span.size, spacing)
    } else {
        0.0
    };
    items.push(ShapedItem {
        text: item.range.clone(),
        glyphs: start..glyphs.len(),
        face: face_index(faces, item.typeface),
        span: item.span,
        level: item.level,
        paragraph_level: item.paragraph_level,
        script: item.script,
        spacing,
    });
    spacing
}

pub(crate) fn push_new_item(
    (shaper, items, glyphs, faces): (
        &mut Shaper,
        &mut Vec<ShapedItem>,
        &mut ShapedGlyphs,
        &mut crate::small_one::SmallOneWord<Typeface>,
    ),
    input: &LayoutInput<'_>,
    item: &TextItem<'_>,
) {
    let start = glyphs.len();
    shape_item(
        shaper,
        input,
        item,
        (input.text, 0..input.text.len()),
        glyphs,
    );
    if push_item_record(items, glyphs, faces, input, item, start) < 0.0 {
        shaper.note_ink_reach(InkReach::Lines);
    }
}
