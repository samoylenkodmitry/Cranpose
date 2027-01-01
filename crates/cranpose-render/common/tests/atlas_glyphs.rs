use cranpose_render_common::{
    glyph_mask::{GlyphMask, GlyphMaskCache, GlyphMaskKey},
    text_atlas::{DrawAtlasGlyphs, draw_solid_text},
    text_raster::TextRasterRequest,
};
use cranpose_text::{GlyphId, Typeface};
use cranpose_ui_graphics::Color;

// A glyph that a renderer draws from an atlas: its mask's box, in device
// pixels from the text's top left corner.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AtlasGlyph {
    pub(crate) key: GlyphMaskKey,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) color: Color,
    pub(crate) mask: GlyphMask,
}

struct Collect<'a> {
    cache: &'a mut GlyphMaskCache,
    glyphs: Vec<AtlasGlyph>,
}

impl DrawAtlasGlyphs for Collect<'_> {
    type Style = (GlyphMaskKey, Color);

    fn style(&mut self, masks: GlyphMaskKey, color: Color) -> Self::Style {
        (masks, color)
    }

    fn draw(
        &mut self,
        (masks, color): &Self::Style,
        typeface: &Typeface,
        glyph: GlyphId,
        (x, y): (i32, i32),
    ) {
        let key = masks.with_glyph(glyph);
        if let Some(mask) = self.cache.mask_of(key, typeface) {
            self.glyphs.push(AtlasGlyph {
                key,
                x: x + mask.left,
                y: y + mask.top,
                width: mask.width,
                height: mask.height,
                color: *color,
                mask: mask.clone(),
            });
        }
    }
}

// The glyphs of `request` that cover a pixel, their masks in `cache`.
// `None` for a text that cannot draw from an atlas.
pub(crate) fn atlas_glyphs(
    request: TextRasterRequest<'_>,
    cache: &mut GlyphMaskCache,
) -> Option<Vec<AtlasGlyph>> {
    let hinting = cache.static_hinting();
    let mut collect = Collect {
        cache,
        glyphs: Vec::new(),
    };
    draw_solid_text(request, hinting, &mut collect).then_some(collect.glyphs)
}
