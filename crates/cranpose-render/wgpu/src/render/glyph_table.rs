use cranpose_render_common::{
    glyph_mask::{GlyphMask, GlyphMaskKey},
    text_mask_gamma::TextLuminance,
};
use cranpose_text::GlyphId;
use cranpose_ui_graphics::Color;

use super::glyph_atlas::GlyphAtlasEntry;

const SLOTS: usize = 512;
#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
pub(crate) const GLYPH_TABLE_SLOTS_WORDS: usize = SLOTS / 64;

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
    pub(super) entry: GlyphAtlasEntry,
}

impl GlyphPlace {
    // `None` for a mask whose box sits past what the record holds.
    pub(super) fn of(mask: &GlyphMask, entry: GlyphAtlasEntry) -> Option<Self> {
        let ink = mask.ink;
        let edge = |at: usize| u16::try_from(at).ok();
        Some(Self {
            left: i16::try_from(mask.left).ok()?,
            top: i16::try_from(mask.top).ok()?,
            ink: [
                edge(ink.left)?,
                edge(ink.top)?,
                edge(ink.right)?,
                edge(ink.bottom)?,
            ],
            entry,
        })
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    #[inline]
    pub(super) fn to_quad(
        self,
        at: [i32; 2],
        origin: [f32; 2],
        atlas_texels: super::glyph_instance::AtlasTexels,
        color: super::glyph_instance::GlyphColor,
    ) -> Option<([i32; 2], super::GlyphInstance)> {
        (self.entry.width != 0).then(|| {
            let pos = [at[0] + i32::from(self.left), at[1] + i32::from(self.top)];
            let quad = super::GlyphInstance {
                place: [origin[0] + pos[0] as f32, origin[1] + pos[1] as f32],
                texels: atlas_texels.moved(self.entry.x, self.entry.y),
                size: [self.entry.width, self.entry.height],
                color,
            };
            (pos, quad)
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
    slots: Option<Box<[Slot; SLOTS]>>,
    last_style: u32,
    mru_luminance: Option<([u32; 3], TextLuminance)>,
}

impl GlyphTable {
    // Latin letters and digits stand within a hundred glyph ids in most fonts,
    // so the letters of the next style take the slots after them.
    #[inline]
    fn slot_of(style: GlyphStyle, glyph: GlyphId) -> usize {
        const { assert!(SLOTS.is_power_of_two(), "SLOTS must be a power of two") };
        (style.0.wrapping_mul(97).wrapping_add(glyph.0)) as usize & (SLOTS - 1)
    }

    // The number of the style `key`, the same until [`Self::clear`] while
    // a frame draws no more styles than the table keeps.
    #[inline]
    pub(super) fn style(&mut self, key: GlyphStyleKey) -> GlyphStyle {
        match self.styles.iter().find(|(held, _)| *held == key) {
            Some((_, style)) => *style,
            None => self.add_style(key),
        }
    }

    pub(super) fn luminance(&mut self, color: Color) -> TextLuminance {
        let rgb = [color.0.to_bits(), color.1.to_bits(), color.2.to_bits()];
        if let Some((held, luminance)) = self.mru_luminance
            && held == rgb
        {
            return luminance;
        }
        self.compute_luminance(rgb, color)
    }

    #[cold]
    #[inline(never)]
    fn compute_luminance(&mut self, rgb: [u32; 3], color: Color) -> TextLuminance {
        let luminance = TextLuminance::of_color(color);
        self.mru_luminance = Some((rgb, luminance));
        luminance
    }

    #[cold]
    #[inline(never)]
    fn add_style(&mut self, key: GlyphStyleKey) -> GlyphStyle {
        if self.slots.is_none() {
            let empty = Slot {
                style: GlyphStyle(0),
                glyph: GlyphId(0),
                place: GlyphPlace::default(),
            };
            self.slots = Some(
                vec![empty; SLOTS]
                    .into_boxed_slice()
                    .try_into()
                    .ok()
                    .expect("glyph table has SLOTS entries"),
            );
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
        let slots = self.slots.as_deref()?;
        let slot = &slots[Self::slot_of(style, glyph)];
        (slot.style == style && slot.glyph == glyph).then_some(slot.place)
    }

    pub(super) fn put(&mut self, style: GlyphStyle, glyph: GlyphId, place: GlyphPlace) {
        if let Some(slots) = self.slots.as_deref_mut() {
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
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    #[inline]
    pub(super) fn lookup_style(&self, key: GlyphStyleKey) -> Option<GlyphStyle> {
        self.styles
            .iter()
            .find(|(held, _)| *held == key)
            .map(|(_, style)| *style)
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    #[inline]
    pub(super) fn lookup_place(
        &self,
        style: GlyphStyle,
        glyph: GlyphId,
    ) -> Option<(usize, GlyphPlace)> {
        let slots = self.slots.as_deref()?;
        let index = Self::slot_of(style, glyph);
        let slot = &slots[index];
        (slot.style == style && slot.glyph == glyph).then_some((index, slot.place))
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    pub(super) fn slot_key(&self, index: usize) -> Option<GlyphStyleKey> {
        let slot = self.slots.as_deref()?.get(index)?;
        let (style_key, _) = self.styles.iter().find(|(_, style)| *style == slot.style)?;
        Some(style_key.with_glyph(slot.glyph))
    }
}
