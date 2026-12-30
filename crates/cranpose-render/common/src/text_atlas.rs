//! A laid-out text's glyphs for a renderer that draws solid glyphs from an
//! atlas of their masks.

use cranpose_text::{FontHinting, GlyphId, PlainRunGlyphs, Typeface};
use cranpose_ui::{Color, text::TextMotion};

use crate::{
    glyph_mask::GlyphMaskKey,
    text_glyphs::{
        DrawGlyphs, SolidPaint, SpanPaints, draw_plain_run_default, place_glyphs,
        place_single_paint_glyphs, visit_span_styles,
    },
    text_raster::TextRasterRequest,
};

/// Draws the glyphs of a text from an atlas of their masks.
pub trait DrawAtlasGlyphs {
    /// What the glyphs of one typeface, size and color share.
    type Style;

    /// The style of the glyphs whose masks are those of `masks` with their
    /// own glyph ids, drawn in `color`. A text asks for it once for the
    /// glyphs of a line that share it.
    fn style(&mut self, masks: GlyphMaskKey, color: Color) -> Self::Style;

    /// Draws `glyph` of `typeface` with its origin at `at`, whole device
    /// pixels from the text's top left corner. The glyph may cover no pixel.
    fn draw(&mut self, style: &Self::Style, typeface: &Typeface, glyph: GlyphId, at: (i32, i32));

    /// Draws plain horizontal `glyphs` of `typeface` whose baseline sits at `y`
    /// whole device pixels from the text's top left corner, scaled by `scale`.
    /// Returns `true` if drawn, or `false` to fall back to per-glyph drawing.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn draw_plain_run(
        &mut self,
        style: &Self::Style,
        typeface: &Typeface,
        glyphs: PlainRunGlyphs<'_>,
        scale: f32,
        y: i32,
    ) -> bool {
        draw_plain_run_default(glyphs, scale, y, |glyph, at| {
            self.draw(style, typeface, glyph, at);
        })
    }
}

struct SolidText<'d, D>(&'d mut D);

impl<'a, D: DrawAtlasGlyphs> DrawGlyphs<'a> for SolidText<'_, D> {
    type Paint = SolidPaint;
    type Style = D::Style;

    #[inline]
    fn style(
        &mut self,
        paint: &'a SolidPaint,
        typeface: &'a Typeface,
        size: f32,
        scale: f32,
    ) -> D::Style {
        let masks = paint.drawing.mask_key(typeface, size, scale);
        self.0.style(masks, paint.color)
    }

    #[inline]
    fn draw(&mut self, style: &D::Style, typeface: &'a Typeface, glyph: GlyphId, at: (i32, i32)) {
        self.0.draw(style, typeface, glyph, at);
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn draw_plain_run(
        &mut self,
        style: &D::Style,
        typeface: &'a Typeface,
        glyphs: PlainRunGlyphs<'a>,
        scale: f32,
        y: i32,
    ) -> bool {
        self.0.draw_plain_run(style, typeface, glyphs, scale, y)
    }
}

#[inline]
fn place_plain_solid_text(
    request: TextRasterRequest<'_>,
    hinting: FontHinting,
    lines: std::ops::Range<usize>,
    to: &mut impl DrawAtlasGlyphs,
) -> bool {
    let Some(paint) = SolidPaint::of(&request.style.span_style, &request, hinting) else {
        return false;
    };
    if paint.color.3 <= 0.0 {
        return true;
    }
    place_single_paint_glyphs(request.layout, &paint, request.scale, lines, SolidText(to));
    true
}

/// Gives `to` each glyph of plain (unspanned) `request`, its mask hinted as
/// `hinting` says. Returns `false`, giving it none, for a spanned text or one
/// that cannot draw from an atlas: in motion, with a gradient, a shadow or a
/// stroke, or in a color font whose colors the build draws.
#[inline]
#[must_use]
pub fn draw_plain_solid_text(
    request: TextRasterRequest<'_>,
    hinting: FontHinting,
    to: &mut impl DrawAtlasGlyphs,
) -> bool {
    if request.is_degenerate() {
        return true;
    }
    if !request.text.is_plain()
        || request.motion() != TextMotion::Static
        || (cfg!(feature = "color-glyphs")
            && request.layout.typefaces().iter().any(Typeface::is_color))
    {
        return false;
    }
    place_plain_solid_text(request, hinting, 0..request.layout.line_count(), to)
}

/// Gives `to` each glyph of `request`, its mask hinted as `hinting` says.
/// Returns false, giving it none, for a text that cannot draw from an atlas:
/// one in motion, with a gradient, a shadow or a stroke, or in a color font
/// whose colors the build draws.
#[inline]
#[must_use]
pub fn draw_solid_text(
    request: TextRasterRequest<'_>,
    hinting: FontHinting,
    to: &mut impl DrawAtlasGlyphs,
) -> bool {
    draw_solid_text_lines(request, hinting, 0..request.layout.line_count(), to)
}

/// Gives `to` each glyph of `lines` from `request`, its mask hinted as
/// `hinting` says. Returns `false`, giving it none, for a partial line range
/// of a spanned text or a text that cannot draw from an atlas: one in motion,
/// with a gradient, a shadow or a stroke, or in a color font whose colors the
/// build draws.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
#[must_use]
pub fn draw_solid_text_lines(
    request: TextRasterRequest<'_>,
    hinting: FontHinting,
    lines: std::ops::Range<usize>,
    to: &mut impl DrawAtlasGlyphs,
) -> bool {
    if request.is_degenerate() {
        return true;
    }
    if request.motion() != TextMotion::Static
        || (cfg!(feature = "color-glyphs")
            && request.layout.typefaces().iter().any(Typeface::is_color))
    {
        return false;
    }
    let line_count = request.layout.line_count();
    let end = lines.end.min(line_count);
    let start = lines.start.min(end);
    if request.text.is_plain() {
        return place_plain_solid_text(request, hinting, start..end, to);
    }
    if start != 0 || end != line_count {
        return false;
    }
    draw_solid_spanned_text(request, hinting, to)
}

// Keeps the cold multi-span fallback from duplicating `GlyphWriter::draw` and
// `GlyphWriter::style` beside the plain-text fast path.
struct ColdSolidText<'d, D>(&'d mut D);

impl<'a, D: DrawAtlasGlyphs> DrawGlyphs<'a> for ColdSolidText<'_, D> {
    type Paint = SolidPaint;
    type Style = D::Style;

    #[inline(never)]
    fn style(
        &mut self,
        paint: &'a SolidPaint,
        typeface: &'a Typeface,
        size: f32,
        scale: f32,
    ) -> D::Style {
        SolidText(self.0).style(paint, typeface, size, scale)
    }

    #[inline(never)]
    fn draw(&mut self, style: &D::Style, typeface: &'a Typeface, glyph: GlyphId, at: (i32, i32)) {
        SolidText(self.0).draw(style, typeface, glyph, at);
    }
}

#[cold]
#[inline(never)]
fn draw_solid_spanned_text(
    request: TextRasterRequest<'_>,
    hinting: FontHinting,
    to: &mut impl DrawAtlasGlyphs,
) -> bool {
    let mut paints = SpanPaints::default();
    let mut solid = true;
    visit_span_styles(
        request.text,
        request.style,
        |range, merged| match SolidPaint::of(merged, &request, hinting) {
            Some(paint) => paints.push(range, paint),
            None => solid = false,
        },
    );
    if !solid {
        return false;
    }
    place_glyphs(request.layout, &paints, request.scale, ColdSolidText(to));
    true
}
