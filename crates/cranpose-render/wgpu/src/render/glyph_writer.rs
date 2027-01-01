use cranpose_render_common::{
    glyph_mask::{GlyphMaskCache, GlyphMaskKey},
    text_atlas::DrawAtlasGlyphs,
    text_mask_gamma::TextLuminance,
};
use cranpose_text::{GlyphId, PlainRunGlyphs, Typeface};
use cranpose_ui_graphics::{Color, whole};

use super::{
    GlyphInstance, GlyphRunBounds,
    glyph_atlas::TextGlyphAtlas,
    glyph_instance::GlyphColor,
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
    // What the glyphs written cover from the origin.
    pub(super) bounds: GlyphRunBounds,
    // Whether the atlas had no room for a glyph.
    pub(super) full: bool,
}

#[derive(Clone, Copy)]
pub(super) struct WrittenStyle {
    number: GlyphStyle,
    color: GlyphColor,
}

impl GlyphWriter<'_> {
    #[cold]
    #[inline(never)]
    fn find_place(
        &mut self,
        style: WrittenStyle,
        typeface: &Typeface,
        glyph: GlyphId,
    ) -> GlyphPlace {
        if self.full {
            return GlyphPlace::default();
        }
        let Some(key) = self.atlas.table().style_key(style.number) else {
            return GlyphPlace::default();
        };
        let found = self.atlas.find_place(
            (style.number, &key),
            (typeface, glyph),
            self.masks,
            self.stats,
        );
        self.full = found.is_none();
        found.unwrap_or_default()
    }

    // A cached label needs neither the typeface lookup nor a second glyph loop.
    #[cold]
    fn draw_tail(
        &mut self,
        style: &WrittenStyle,
        typeface: &Typeface,
        first: (GlyphId, f32),
        rest: PlainRunGlyphs<'_>,
        scale: f32,
        y: i32,
    ) {
        for (glyph, x) in std::iter::once(first).chain(rest) {
            self.draw(style, typeface, glyph, (whole::round_to_i32(x * scale), y));
        }
    }
}

impl DrawAtlasGlyphs for GlyphWriter<'_> {
    type Style = WrittenStyle;

    #[inline]
    fn style(&mut self, masks: GlyphMaskKey, color: Color) -> WrittenStyle {
        let color = GlyphColor::of(color);
        let key = GlyphStyleKey {
            masks,
            luminance: TextLuminance::of_srgb(color.rgb()),
        };
        WrittenStyle {
            number: self.atlas.style(key),
            color,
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
            None => self.find_place(*style, typeface, glyph),
        };
        if place.is_empty() {
            return;
        }
        let (min, max) = place.ink_box([at.0, at.1]);
        self.bounds.add_box(min, max);
        self.quads
            .push(place.instance([at.0, at.1], self.origin, style.color));
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn draw_plain_run(
        &mut self,
        style: &WrittenStyle,
        typeface: &Typeface,
        mut glyphs: PlainRunGlyphs<'_>,
        scale: f32,
        y: i32,
    ) -> bool {
        if style.color.is_transparent() {
            return true;
        }
        if let Some(first) = self.atlas.table().write_cached_prefix(
            (style.number, style.color),
            (&mut glyphs, scale, y),
            self.origin,
            (self.quads, &mut self.bounds),
            |_| {},
        ) {
            self.draw_tail(style, typeface, first, glyphs, scale, y);
        }
        true
    }
}
