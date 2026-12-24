use crate::{
    font_family_resolver::FontFamilyResolver,
    glyph_id::GlyphId,
    index_range::narrow,
    layout_body::LayoutBody,
    layout_input::LayoutInput,
    line_box::FontExtent,
    line_runs::piece_extent,
    placeholder_box::PlaceholderBox,
    shaped_glyphs::{BreakBefore, ShapedGlyph, ShapedGlyphs},
    shaped_item::{Piece, ShapedItem, face_index},
    shaping_span::ShapingSpan,
    small_one::SmallOneWord,
    typeface::Typeface,
};

/// The room that a paragraph leaves in its lines for placeholders. The layout
/// of a text that holds some gives it.
#[derive(Clone, Copy, Debug)]
pub struct ParagraphPlaceholders<'a> {
    boxes: &'a [PlaceholderBox],
    // Functions, so an application with no such text links no code of them.
    hold: fn(&[PlaceholderBox], &LayoutInput<'_>, &FontFamilyResolver, ItemsOf<'_>),
    line_extent: fn(&[PlaceholderBox], &LayoutInput<'_>, &[Piece], &LayoutBody) -> FontExtent,
}

// The typefaces, the items and the glyphs of a paragraph just shaped.
pub(crate) type ItemsOf<'a> = (
    &'a mut SmallOneWord<Typeface>,
    &'a mut [ShapedItem],
    &'a mut ShapedGlyphs,
);

impl<'a> ParagraphPlaceholders<'a> {
    pub(crate) fn new(boxes: &'a [PlaceholderBox]) -> Self {
        Self {
            boxes,
            hold: hold_boxes,
            line_extent: extent_with_boxes,
        }
    }

    // Puts a glyph that draws nothing in place of the glyphs of each of the
    // items of `input` that a placeholder takes the place of, in the typeface
    // its span asks for. The room of a placeholder is the spacing of its first
    // item's glyph, which any width takes exactly.
    pub(crate) fn hold(
        &self,
        input: &LayoutInput<'_>,
        resolver: &FontFamilyResolver,
        shaped: ItemsOf<'_>,
    ) {
        (self.hold)(self.boxes, input, resolver, shaped);
    }

    // The extent of a line of `pieces` with the room of its placeholders.
    pub(crate) fn line_extent(
        &self,
        input: &LayoutInput<'_>,
        pieces: &[Piece],
        layout: &LayoutBody,
    ) -> FontExtent {
        (self.line_extent)(self.boxes, input, pieces, layout)
    }
}

// The glyph a line keeps the room of a placeholder with: the one fonts name
// for a deleted glyph, which no font draws and no text holds.
const PLACEHOLDER_GLYPH: GlyphId = GlyphId(0xFFFF);

fn hold_boxes(
    boxes: &[PlaceholderBox],
    input: &LayoutInput<'_>,
    resolver: &FontFamilyResolver,
    (faces, items, glyphs): ItemsOf<'_>,
) {
    for held in boxes {
        let span = &input.spans[held.span];
        for item in items.iter_mut().filter(|item| item.span == held.span) {
            let start = glyphs.len();
            glyphs.push_plain(ShapedGlyph::new(
                PLACEHOLDER_GLYPH,
                narrow(item.text.start),
                0,
                BreakBefore::Safe,
            ));
            item.glyphs = start..glyphs.len();
            item.spacing = if item.text.start == span.range.start {
                held.width
            } else {
                0.0
            };
            if let Some(face) = resolver.resolve(span.font) {
                item.face = face_index(faces, face);
            }
        }
    }
}

fn extent_with_boxes(
    boxes: &[PlaceholderBox],
    input: &LayoutInput<'_>,
    pieces: &[Piece],
    layout: &LayoutBody,
) -> FontExtent {
    pieces.iter().fold(FontExtent::NONE, |line, piece| {
        let face = piece_extent(piece, layout);
        let line = line.holding(face, piece.baseline_shift);
        // An ellipsis stands at the text it replaces and holds none of it.
        let holds = |span: &ShapingSpan<'_>| {
            !piece.text.is_empty() && span.range.contains(&piece.text.start)
        };
        let held = boxes.iter().find(|held| holds(&input.spans[held.span]));
        held.map_or(line, |held| {
            let widened = held.line_extent(face, input.lengths.grid);
            line.holding(widened, piece.baseline_shift)
        })
    })
}
