use std::ops::Range;

use crate::{
    font_family_resolver::FontFamilyResolver,
    index_range::narrow,
    layout_body::LayoutBody,
    layout_input::{LayoutInput, ParagraphLengths},
    line_box::FontExtent,
    shaped_item::{Piece, scale},
    text_layout::LineRun,
    typeface::Typeface,
};

// Puts a line's pieces, already in visual order, into runs from its visible
// text's left edge; returns the runs and the visible width.
pub(crate) fn place_runs(
    pieces: &[Piece],
    lengths: &ParagraphLengths,
    visible: usize,
    out: &mut Vec<LineRun>,
) -> (Range<usize>, f32) {
    let first = out.len();
    let mut x = 0.0;
    let mut visible_left = None;
    let mut width = 0.0;
    for piece in pieces {
        if piece.text.start < visible || piece.text.is_empty() {
            visible_left.get_or_insert(x);
            width += piece.width;
        }
        out.push(LineRun {
            text: piece.text.clone().into(),
            glyphs: piece.glyphs.clone().into(),
            face: narrow(piece.face),
            size: piece.advances.size,
            spacing: piece.spacing,
            spaces: 0,
            word_spacing: 0.0,
            baseline_shift: piece.baseline_shift,
            level: piece.level,
            x: x - lengths.lead_short_of_half(piece.spacing),
            width: piece.width,
            shift: 0.0,
        });
        x += piece.width;
    }
    if let Some(left) = visible_left.filter(|&left| left != 0.0) {
        for run in &mut out[first..] {
            run.x -= left;
        }
    }
    (first..out.len(), width)
}

// The extent of `face` at `scale` pixels per design unit.
pub(crate) fn font_extent(face: &Typeface, scale: f32) -> FontExtent {
    let metrics = face.line_metrics();
    FontExtent::new(
        metrics.ascent * scale,
        -metrics.descent * scale,
        metrics.line_gap * scale,
    )
}

// The tallest ascent and deepest descent of the typefaces of a line's
// pieces, so a fallback font taller than the text's own font
// makes room for itself, as Android's fallback line spacing does. A line
// with no text takes the typeface of its span.
pub(crate) fn line_extent(
    pieces: &[Piece],
    input: &LayoutInput<'_>,
    resolver: &FontFamilyResolver,
    layout: &LayoutBody,
    start: usize,
) -> FontExtent {
    if pieces.is_empty() {
        let span = input
            .spans
            .iter()
            .find(|span| span.range.contains(&start))
            .or_else(|| input.spans.last());
        return span
            .and_then(|span| {
                let face = resolver.resolve(span.font)?;
                Some(font_extent(face, scale(span, face)))
            })
            .unwrap_or(FontExtent::NONE);
    }
    if let Some(placeholders) = input.placeholders {
        return placeholders.line_extent(input, pieces, layout);
    }
    pieces.iter().fold(FontExtent::NONE, |line, piece| {
        line.holding(piece_extent(piece, layout), piece.baseline_shift)
    })
}

// The extent of the typeface of `piece` at the size its text asks for.
#[inline]
pub(crate) fn piece_extent(piece: &Piece, layout: &LayoutBody) -> FontExtent {
    font_extent(&layout.faces()[piece.face], piece.advances.of_line())
}
