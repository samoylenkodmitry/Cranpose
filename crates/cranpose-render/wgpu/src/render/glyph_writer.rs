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
    source: GlyphSource<'a>,
    pub(super) quads: &'a mut Vec<GlyphInstance>,
    // Where the text's top left corner sits, in the space of the quads.
    origin: [f32; 2],
    // What the glyphs written cover from the origin.
    pub(super) bounds: GlyphRunBounds,
}

struct GlyphSource<'a> {
    atlas: &'a mut TextGlyphAtlas,
    masks: &'a mut GlyphMaskCache,
    stats: &'a mut FrameStats,
    full: bool,
}

#[derive(Clone, Copy)]
pub(super) struct WrittenStyle {
    number: GlyphStyle,
    color: GlyphColor,
}

impl<'a> GlyphWriter<'a> {
    pub(super) fn new(
        atlas: &'a mut TextGlyphAtlas,
        masks: &'a mut GlyphMaskCache,
        stats: &'a mut FrameStats,
        quads: &'a mut Vec<GlyphInstance>,
        origin: [f32; 2],
    ) -> Self {
        Self {
            source: GlyphSource {
                atlas,
                masks,
                stats,
                full: false,
            },
            quads,
            origin,
            bounds: GlyphRunBounds::EMPTY,
        }
    }

    pub(super) fn is_full(&self) -> bool {
        self.source.full
    }
}

impl GlyphSource<'_> {
    #[inline]
    fn with_place(
        &mut self,
        style: GlyphStyle,
        typeface: &Typeface,
        glyph: GlyphId,
        write: impl FnOnce(&GlyphPlace),
    ) {
        let missing;
        let place = match self.atlas.recent_place(style, glyph) {
            Some(place) => place,
            None => {
                missing = self.find_place(style, typeface, glyph);
                &missing
            }
        };
        write(place);
    }

    #[cold]
    #[inline(never)]
    fn find_place(&mut self, style: GlyphStyle, typeface: &Typeface, glyph: GlyphId) -> GlyphPlace {
        if self.full {
            return GlyphPlace::default();
        }
        let Some(key) = self.atlas.table().style_key(style) else {
            return GlyphPlace::default();
        };
        let place = self
            .atlas
            .find_place((style, &key), (typeface, glyph), self.masks, self.stats);
        self.full = place.is_none();
        place.unwrap_or_default()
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
            number: self.source.atlas.style(key),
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
        self.source
            .with_place(style.number, typeface, glyph, |place| {
                place.write(
                    style.color,
                    || [at.0, at.1],
                    self.origin,
                    self.quads,
                    &mut self.bounds,
                );
            });
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn draw_plain_run(
        &mut self,
        style: &WrittenStyle,
        typeface: &Typeface,
        glyphs: PlainRunGlyphs<'_>,
        scale: f32,
        y: i32,
    ) -> bool {
        if style.color.is_transparent() {
            return true;
        }
        let mut bounds = self.bounds;
        for (glyph, x) in glyphs {
            self.source
                .with_place(style.number, typeface, glyph, |place| {
                    place.write(
                        style.color,
                        || [whole::round_to_i32(x * scale), y],
                        self.origin,
                        self.quads,
                        &mut bounds,
                    );
                });
        }
        self.bounds = bounds;
        true
    }
}
