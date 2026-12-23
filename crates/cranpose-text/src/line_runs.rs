use std::ops::Range;

use crate::{
    font_family_resolver::FontFamilyResolver,
    index_range::narrow,
    layout_body::LayoutBody,
    layout_input::{LayoutInput, ParagraphLengths},
    line_box::FontExtent,
    shaped_item::{Piece, scale},
    shaping_span::ShapingSpan,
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
    // One test a line, so a text with no placeholder pays nothing for them.
    if pieces.is_empty() || !input.placeholders.is_empty() {
        return rare_extent(pieces, input, resolver, layout, start);
    }
    pieces
        .iter()
        .fold(FontExtent::new(0.0, 0.0, 0.0), |line, piece| {
            line.holding(piece_extent(piece, layout), piece.baseline_shift)
        })
}

// The extent of the typeface of `piece` at the size its text asks for.
#[inline]
fn piece_extent(piece: &Piece, layout: &LayoutBody) -> FontExtent {
    font_extent(&layout.faces()[piece.face], piece.advances.of_line())
}

// The extent of a line with no text or in a text with placeholders, whose room
// a line holds too.
#[inline(never)]
fn rare_extent(
    pieces: &[Piece],
    input: &LayoutInput<'_>,
    resolver: &FontFamilyResolver,
    layout: &LayoutBody,
    start: usize,
) -> FontExtent {
    let none = FontExtent::new(0.0, 0.0, 0.0);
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
            .unwrap_or(none);
    }
    pieces.iter().fold(none, |line, piece| {
        let face = piece_extent(piece, layout);
        let line = line.holding(face, piece.baseline_shift);
        // An ellipsis stands at the text it replaces and holds none of it.
        let holds = |span: &ShapingSpan<'_>| {
            !piece.text.is_empty() && span.range.contains(&piece.text.start)
        };
        let mut placeholders = input.placeholders.iter();
        let held = placeholders.find(|held| input.spans.get(held.span).is_some_and(holds));
        held.map_or(line, |held| {
            let widened = held.line_extent(face, input.lengths.grid);
            line.holding(widened, piece.baseline_shift)
        })
    })
}
