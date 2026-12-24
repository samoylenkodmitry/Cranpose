//! A laid-out text's glyphs for a renderer that draws solid glyphs from an
//! atlas of their masks.

use cranpose_text::Typeface;
use cranpose_ui::{Color, text::TextMotion};

use crate::{
    glyph_mask::{GlyphInk, GlyphMaskCache, GlyphMaskKey, MaskPlacement},
    text_glyphs::{SpanPaints, visit_placed_glyphs},
    text_raster::TextRasterRequest,
};

/// Where a glyph whose mask an atlas holds draws, and in which color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtlasGlyph {
    /// The key of the glyph's mask.
    pub key: GlyphMaskKey,
    /// Where the mask's left edge sits, in device pixels from the text's
    /// top left corner.
    pub x: i32,
    /// Where the mask's top edge sits.
    pub y: i32,
    /// The mask's width in pixels.
    pub width: usize,
    /// The mask's height in pixels.
    pub height: usize,
    /// The color the glyph draws in.
    pub color: Color,
}

/// The box of the pixels a run's glyphs cover with coverage, in device
/// pixels from the text's top left corner: `min` included, `max` excluded,
/// `min` past `max` for a run that covers no pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunInk {
    /// The left and top edges.
    pub min: [i32; 2],
    /// The right and bottom edges.
    pub max: [i32; 2],
}

impl RunInk {
    /// The ink of a run that covers no pixel.
    pub const EMPTY: Self = Self {
        min: [i32::MAX; 2],
        max: [i32::MIN; 2],
    };

    /// Grows the box by `ink` of a mask whose box starts at `x`, `y`.
    pub fn add(&mut self, x: i32, y: i32, ink: GlyphInk) {
        if ink.left >= ink.right || ink.top >= ink.bottom {
            return;
        }
        let at = |origin: i32, offset: usize| {
            origin.saturating_add(i32::try_from(offset).unwrap_or(i32::MAX))
        };
        self.min = [
            self.min[0].min(at(x, ink.left)),
            self.min[1].min(at(y, ink.top)),
        ];
        self.max = [
            self.max[0].max(at(x, ink.right)),
            self.max[1].max(at(y, ink.bottom)),
        ];
    }
}

#[inline]
fn push_atlas_glyph(
    ink: &mut RunInk,
    out: &mut Vec<AtlasGlyph>,
    key: GlyphMaskKey,
    pos: (i32, i32),
    mask: MaskPlacement,
    color: Color,
) {
    let (x, y) = (pos.0 + mask.left, pos.1 + mask.top);
    ink.add(x, y, mask.ink);
    out.push(AtlasGlyph {
        key,
        x,
        y,
        width: mask.width,
        height: mask.height,
        color,
    });
}

/// Appends to `out` each glyph of `request` that puts pixels down, its mask
/// in `glyph_cache`, placed from the text's top left corner, and returns the
/// ink of those glyphs. Returns `None`, appending nothing, for a text that
/// cannot draw from an atlas: one in motion, with a gradient, a shadow or a
/// stroke, or in a color font whose colors the build draws.
pub fn collect_solid_text_atlas_run(
    request: TextRasterRequest<'_>,
    glyph_cache: &mut GlyphMaskCache,
    out: &mut Vec<AtlasGlyph>,
) -> Option<RunInk> {
    let mut ink = RunInk::EMPTY;
    if request.is_degenerate() {
        return Some(ink);
    }
    let mut paints = SpanPaints::default();
    paints.fill(request, glyph_cache.hinting(request.motion()));
    if request.motion() != TextMotion::Static
        || (cfg!(feature = "color-glyphs")
            && request.layout.typefaces().iter().any(Typeface::is_color))
        || !paints.all(|paint| {
            paint.solid_color().is_some() && paint.shadow.is_none() && paint.stroke.is_none()
        })
    {
        return None;
    }
    let mut total_glyphs = 0usize;
    for line in 0..request.layout.line_count() {
        for run in request.layout.glyph_runs(line) {
            total_glyphs += run.glyph_len();
        }
    }
    out.reserve(total_glyphs);
    let mut placer = glyph_cache.placer();
    visit_placed_glyphs(request.layout, &paints, request.scale, |glyph| {
        let Some(color) = glyph.paint.solid_color() else {
            return;
        };
        if let Some(mask) = placer.lookup(glyph.key, glyph.typeface) {
            push_atlas_glyph(&mut ink, out, glyph.key, (glyph.x, glyph.y), mask, color);
        }
    });
    Some(ink)
}
