use cranpose_render_common::{
    glyph_mask::{GlyphMaskCache, GlyphMaskKey},
    text_atlas::DrawAtlasGlyphs,
};
use cranpose_text::{GlyphId, Typeface};
use cranpose_ui_graphics::Color;

use super::{
    GlyphInstance, GlyphRunBounds,
    glyph_atlas::TextGlyphAtlas,
    glyph_instance::{AtlasTexels, GlyphColor},
    glyph_table::{GlyphPlace, GlyphStyle, GlyphStyleKey},
};
use crate::gpu_stats::FrameStats;

// The glyphs of a text as quads, each written once where it is drawn from.
pub(super) struct GlyphWriter<'a> {
    pub(super) atlas: &'a mut TextGlyphAtlas,
    pub(super) masks: &'a mut GlyphMaskCache,
    pub(super) stats: &'a mut FrameStats,
    pub(super) quads: &'a mut Vec<GlyphInstance>,
    // The first texel of the atlas.
    pub(super) atlas_texels: AtlasTexels,
    // Where the text's top left corner sits, in the space of the quads.
    pub(super) origin: [f32; 2],
    // What the glyphs written cover from the origin.
    pub(super) bounds: GlyphRunBounds,
    // Whether the atlas had no room for a glyph.
    pub(super) full: bool,
}

pub(super) struct WrittenStyle {
    number: GlyphStyle,
    key: GlyphStyleKey,
    color: GlyphColor,
}

impl GlyphWriter<'_> {
    #[cold]
    #[inline(never)]
    fn find_place(
        &mut self,
        style: &WrittenStyle,
        typeface: &Typeface,
        glyph: GlyphId,
    ) -> GlyphPlace {
        if self.full {
            return GlyphPlace::default();
        }
        let found = self.atlas.find_place(
            (style.number, &style.key),
            (typeface, glyph),
            self.masks,
            self.stats,
        );
        self.full = found.is_none();
        found.unwrap_or_default()
    }
}

impl DrawAtlasGlyphs for GlyphWriter<'_> {
    type Style = WrittenStyle;

    #[inline]
    fn style(&mut self, masks: GlyphMaskKey, color: Color) -> WrittenStyle {
        let key = GlyphStyleKey {
            masks,
            luminance: self.atlas.luminance(color),
        };
        WrittenStyle {
            number: self.atlas.style(key),
            key,
            color: GlyphColor::of(color),
        }
    }

    // Out of line on wasm to stay inside the page bundle budget; inline into
    // `place_single_paint_glyphs` on native (spanned text stays out of line
    // through `ColdSolidText`).
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn draw(&mut self, style: &WrittenStyle, typeface: &Typeface, glyph: GlyphId, at: (i32, i32)) {
        if style.color.is_transparent() {
            return;
        }
        let place = match self.atlas.recent_place(style.number, glyph) {
            Some(place) => place,
            None => self.find_place(style, typeface, glyph),
        };
        let entry = place.entry;
        if entry.width == 0 {
            return;
        }
        let x = at.0 + i32::from(place.left);
        let y = at.1 + i32::from(place.top);
        self.bounds.add([x, y], place.ink);
        self.quads.push(GlyphInstance {
            place: [self.origin[0] + x as f32, self.origin[1] + y as f32],
            texels: self.atlas_texels.moved(entry.x, entry.y),
            size: [entry.width, entry.height],
            color: style.color,
        });
    }
}
