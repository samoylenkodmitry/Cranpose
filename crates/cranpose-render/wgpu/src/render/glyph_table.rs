use cranpose_render_common::{
    glyph_mask::{GlyphMask, GlyphMaskKey},
    text_mask_gamma::TextLuminance,
};
use cranpose_text::GlyphId;
use cranpose_ui_graphics::Color;

use super::glyph_atlas::{GlyphAtlasEntry, glyph_atlas_uv_rect};

const SLOTS: usize = 512;
const _: () = assert!(SLOTS.is_power_of_two());

// The styles that a frame looks up by comparing: past them the one looked up
// longest ago leaves with its glyphs.
const STYLES: usize = 32;

// Whose glyphs an atlas slot holds: masks that differ in their glyph ids
// alone, corrected for the luminance class of the text they draw, so one
// glyph in light and dark text takes two slots.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct GlyphStyleKey {
    pub(super) masks: GlyphMaskKey,
    pub(super) luminance: TextLuminance,
}

impl GlyphStyleKey {
    pub(super) fn with_glyph(self, glyph: GlyphId) -> Self {
        Self {
            masks: self.masks.with_glyph(glyph),
            ..self
        }
    }
}

// The number of a style in a [`GlyphTable`], which gives each one it adds a new
// number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GlyphStyle(u32);

// Where the box of a glyph's mask sits from the glyph's origin, which part
// of it holds coverage, and where it sits in the atlas: no width and no
// height for a glyph that covers no pixel.
#[derive(Clone, Copy, Default)]
pub(super) struct GlyphPlace {
    pub(super) left: i16,
    pub(super) top: i16,
    // The ink's left, top, right and bottom edges from the box's corner.
    pub(super) ink: [u16; 4],
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) uv: [f32; 4],
    pub(super) uv_bounds: [f32; 4],
}

impl GlyphPlace {
    // `None` for a mask whose box sits past what the record holds.
    pub(super) fn of(mask: &GlyphMask, entry: GlyphAtlasEntry, texel: f32) -> Option<Self> {
        let ink = mask.ink;
        let edge = |at: usize| u16::try_from(at).ok();
        let uv = glyph_atlas_uv_rect(entry, texel);
        Some(Self {
            left: i16::try_from(mask.left).ok()?,
            top: i16::try_from(mask.top).ok()?,
            ink: [
                edge(ink.left)?,
                edge(ink.top)?,
                edge(ink.right)?,
                edge(ink.bottom)?,
            ],
            width: f32::from(entry.width),
            height: f32::from(entry.height),
            uv: [uv.min[0], uv.min[1], uv.max[0], uv.max[1]],
            uv_bounds: uv.sample_bounds,
        })
    }
}

#[derive(Clone, Copy)]
struct Slot {
    style: GlyphStyle,
    glyph: GlyphId,
    place: GlyphPlace,
}

// The places of the glyphs that a frame drew lately. Texts repeat their
// letters: a text looks its style up once and reads each glyph's place here,
// in place of a look for its mask and another for its atlas entry by keys of
// 44 bytes. The table has one size for every font: two glyphs that share a
// slot take turns in it.
#[derive(Default)]
pub(super) struct GlyphTable {
    // The styles looked up since the last clear, the oldest first.
    styles: Vec<(GlyphStyleKey, GlyphStyle)>,
    // No slots until a text draws.
    slots: Vec<Slot>,
    last_style: u32,
    #[cfg(not(target_arch = "wasm32"))]
    mru_style: Option<(GlyphStyleKey, GlyphStyle)>,
    #[cfg(not(target_arch = "wasm32"))]
    mru_luminance: Option<([u32; 3], TextLuminance)>,
}

impl GlyphTable {
    // Latin letters and digits stand within a hundred glyph ids in most fonts,
    // so the letters of the next style take the slots after them.
    #[inline]
    fn slot_of(style: GlyphStyle, glyph: GlyphId) -> usize {
        (style.0.wrapping_mul(97).wrapping_add(glyph.0)) as usize & (SLOTS - 1)
    }

    // The number of the style `key`, the same until [`Self::clear`] while
    // a frame draws no more styles than the table keeps.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn style(&mut self, key: GlyphStyleKey) -> GlyphStyle {
        if let Some((held, style)) = self.mru_style
            && held == key
        {
            return style;
        }
        self.style_slow(key)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    fn style_slow(&mut self, key: GlyphStyleKey) -> GlyphStyle {
        let style = match self.styles.iter().rev().find(|(held, _)| *held == key) {
            Some((_, style)) => *style,
            None => self.add_style(key),
        };
        self.mru_style = Some((key, style));
        style
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn style(&mut self, key: GlyphStyleKey) -> GlyphStyle {
        match self.styles.iter().rev().find(|(held, _)| *held == key) {
            Some((_, style)) => *style,
            None => self.add_style(key),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn luminance(&mut self, color: Color) -> TextLuminance {
        let rgb = [color.0.to_bits(), color.1.to_bits(), color.2.to_bits()];
        if let Some((held, luminance)) = self.mru_luminance
            && held == rgb
        {
            return luminance;
        }
        self.compute_luminance(rgb, color)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[cold]
    #[inline(never)]
    fn compute_luminance(&mut self, rgb: [u32; 3], color: Color) -> TextLuminance {
        let luminance = TextLuminance::of_color(color);
        self.mru_luminance = Some((rgb, luminance));
        luminance
    }

    #[cfg(target_arch = "wasm32")]
    #[inline]
    pub(super) fn luminance(&mut self, color: Color) -> TextLuminance {
        let _ = self;
        TextLuminance::of_color(color)
    }

    #[cold]
    #[inline(never)]
    fn add_style(&mut self, key: GlyphStyleKey) -> GlyphStyle {
        if self.slots.is_empty() {
            let empty = Slot {
                style: GlyphStyle(0),
                glyph: GlyphId(0),
                place: GlyphPlace::default(),
            };
            self.slots.resize(SLOTS, empty);
        }
        if self.styles.len() == STYLES {
            self.styles.remove(0);
        }
        self.last_style = self.last_style.wrapping_add(1);
        let style = GlyphStyle(self.last_style);
        self.styles.push((key, style));
        style
    }

    #[inline]
    pub(super) fn place(&self, style: GlyphStyle, glyph: GlyphId) -> Option<GlyphPlace> {
        let slots = self.slots.first_chunk::<SLOTS>()?;
        let slot = &slots[Self::slot_of(style, glyph)];
        (slot.style == style && slot.glyph == glyph).then_some(slot.place)
    }

    pub(super) fn put(&mut self, style: GlyphStyle, glyph: GlyphId, place: GlyphPlace) {
        if let Some(slots) = self.slots.first_chunk_mut::<SLOTS>() {
            slots[Self::slot_of(style, glyph)] = Slot {
                style,
                glyph,
                place,
            };
        }
    }

    // Forgets every style, and with it the places of its glyphs.
    pub(super) fn clear(&mut self) {
        self.styles.clear();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.mru_style = None;
        }
    }
}
