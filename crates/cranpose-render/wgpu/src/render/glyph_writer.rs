use cranpose_render_common::{
    glyph_mask::{GlyphMaskCache, GlyphMaskKey},
    text_atlas::DrawAtlasGlyphs,
    text_mask_gamma::TextLuminance,
};
use cranpose_text::{GlyphId, Typeface};
use cranpose_ui_graphics::Color;

use super::{
    GlyphInstance, GlyphRunBounds,
    glyph_atlas::{TextGlyphAtlas, glyph_atlas_uv_rect},
    glyph_table::{GlyphPlace, GlyphStyle, GlyphStyleKey},
};
use crate::gpu_stats::FrameStats;

// The glyphs of a text as quads, each written once where it is drawn from.
pub(super) struct GlyphWriter<'a> {
    pub(super) atlas: &'a mut TextGlyphAtlas,
    pub(super) masks: &'a mut GlyphMaskCache,
    pub(super) stats: &'a mut FrameStats,
    pub(super) quads: &'a mut Vec<GlyphInstance>,
    // Where the text's top left corner sits, in the space of the quads.
    pub(super) origin: [f32; 2],
    // One atlas texel's share of the atlas side: see
    // [`TextGlyphAtlas::texel`].
    pub(super) texel: f32,
    // What the glyphs written cover from the origin.
    pub(super) bounds: GlyphRunBounds,
    // Whether the atlas had no room for a glyph.
    pub(super) full: bool,
}

pub(super) struct WrittenStyle {
    number: GlyphStyle,
    key: GlyphStyleKey,
    color: [f32; 4],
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
            luminance: TextLuminance::of_color(color),
        };
        let Color(red, green, blue, alpha) = color;
        WrittenStyle {
            number: self.atlas.style(key),
            key,
            color: [red, green, blue, alpha].map(|channel| channel.clamp(0.0, 1.0)),
        }
    }

    #[inline]
    fn draw(&mut self, style: &WrittenStyle, typeface: &Typeface, glyph: GlyphId, at: (i32, i32)) {
        if style.color[3] <= 0.0 {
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
        let uv = glyph_atlas_uv_rect(entry, self.texel);
        let left = self.origin[0] + x as f32;
        let top = self.origin[1] + y as f32;
        self.quads.push(GlyphInstance {
            rect: [
                left,
                top,
                left + f32::from(entry.width),
                top + f32::from(entry.height),
            ],
            uv: [uv.min[0], uv.min[1], uv.max[0], uv.max[1]],
            uv_bounds: uv.sample_bounds,
            color: style.color,
        });
    }
}
