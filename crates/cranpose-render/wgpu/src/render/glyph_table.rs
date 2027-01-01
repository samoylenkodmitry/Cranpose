use cranpose_render_common::{
    glyph_mask::{GlyphMask, GlyphMaskKey},
    text_mask_gamma::TextLuminance,
};
use cranpose_text::{GlyphId, PlainRunGlyphs};
use cranpose_ui_graphics::whole;

use super::{
    GlyphInstance, GlyphRunBounds,
    glyph_atlas::GlyphAtlasEntry,
    glyph_instance::{AtlasTexels, GlyphColor},
};

const SLOTS: usize = 512;
#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
pub(crate) const GLYPH_TABLE_SLOTS_WORDS: usize = SLOTS / 64;

// The styles that a frame looks up by comparing: past them the one looked up
// longest ago leaves with its glyphs.
const STYLES: usize = 32;

// An odd stride visits every starting slot. This spacing gives the 208
// glyphs across seven styles in the 16-column feed distinct slots.
const STYLE_STRIDE: u32 = 87;

// Whose glyphs an atlas slot holds: masks that differ in their glyph ids
// alone, corrected for the luminance class of the text they draw, so one
// glyph in light and dark text takes two slots.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct GlyphStyleKey {
    pub(super) masks: GlyphMaskKey,
    pub(super) luminance: TextLuminance,
}

impl GlyphStyleKey {
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn with_glyph(self, glyph: GlyphId) -> Self {
        Self {
            masks: self.masks.with_glyph(glyph),
            ..self
        }
    }

    // Compares the fields that vary most across labels first (luminance, size)
    // and skips `glyph_id`, which is always 0 on style keys.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn matches_style(&self, other: &Self) -> bool {
        self.luminance == other.luminance
            && self.masks.size_bits == other.masks.size_bits
            && self.masks.font_hash == other.masks.font_hash
            && self.masks.stroke_bits == other.masks.stroke_bits
            && self.masks.embolden_bits == other.masks.embolden_bits
            && self.masks.skew_bits == other.masks.skew_bits
    }
}

// The number of a style in a [`GlyphTable`], which gives each one it adds a new
// number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GlyphStyle(u32);

// Where the box of a glyph's mask sits from the glyph's origin, its pre-offset
// ink edges from that origin, and its pre-packed atlas texels and size: zero
// width for a glyph that covers no pixel.
#[derive(Clone, Copy, Default)]
pub(super) struct GlyphPlace {
    pub(super) texels: AtlasTexels,
    pub(super) size: [u16; 2],
    pub(super) left: i16,
    pub(super) top: i16,
    // Non-empty (`ink_left < ink_right && ink_top < ink_bottom`) whenever `size[0] != 0`.
    pub(super) ink_left: i16,
    pub(super) ink_top: i16,
    pub(super) ink_right: i16,
    pub(super) ink_bottom: i16,
}

fn ink_edge(base: i32, offset: usize) -> Option<i16> {
    let offset = i32::try_from(offset).ok()?;
    i16::try_from(base.checked_add(offset)?).ok()
}

impl GlyphPlace {
    // `None` for a mask whose box or ink edges sit past what `i16` holds.
    pub(super) fn of(
        mask: &GlyphMask,
        entry: GlyphAtlasEntry,
        atlas_texels: AtlasTexels,
    ) -> Option<Self> {
        let ink = mask.ink;
        if entry.width == 0 || ink.left >= ink.right || ink.top >= ink.bottom {
            return Some(Self::default());
        }
        Some(Self {
            texels: atlas_texels.moved(entry.x, entry.y),
            size: [entry.width, entry.height],
            left: i16::try_from(mask.left).ok()?,
            top: i16::try_from(mask.top).ok()?,
            ink_left: ink_edge(mask.left, ink.left)?,
            ink_top: ink_edge(mask.top, ink.top)?,
            ink_right: ink_edge(mask.left, ink.right)?,
            ink_bottom: ink_edge(mask.top, ink.bottom)?,
        })
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn is_empty(&self) -> bool {
        self.size[0] == 0
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn ink_box(&self, at: [i32; 2]) -> ([i32; 2], [i32; 2]) {
        (
            [
                at[0] + i32::from(self.ink_left),
                at[1] + i32::from(self.ink_top),
            ],
            [
                at[0] + i32::from(self.ink_right),
                at[1] + i32::from(self.ink_bottom),
            ],
        )
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn instance(
        &self,
        at: [i32; 2],
        origin: [f32; 2],
        color: GlyphColor,
    ) -> GlyphInstance {
        GlyphInstance {
            place: [
                origin[0] + (at[0] + i32::from(self.left)) as f32,
                origin[1] + (at[1] + i32::from(self.top)) as f32,
            ],
            texels: self.texels,
            size: self.size,
            color,
        }
    }
}

#[derive(Clone, Copy)]
struct Slot {
    style: GlyphStyle,
    glyph: GlyphId,
    place: GlyphPlace,
}

// The places of the glyphs that drew lately. Texts repeat their letters: a
// text looks its style up once and reads each glyph's place here, in place of
// a look for its mask and another for its atlas entry by keys of 44 bytes.
// The table has one size for every font: two glyphs that share a slot take
// turns in it.
#[derive(Default)]
pub(super) struct GlyphTable {
    // The styles looked up since the last clear, the oldest first.
    styles: Vec<(GlyphStyleKey, GlyphStyle)>,
    // No slots until a text draws.
    slots: Option<Box<[Slot; SLOTS]>>,
    last_style: u32,
}

impl GlyphTable {
    #[inline]
    fn slot_of(style: GlyphStyle, glyph: GlyphId) -> usize {
        const { assert!(SLOTS.is_power_of_two(), "SLOTS must be a power of two") };
        style.0.wrapping_mul(STYLE_STRIDE).wrapping_add(glyph.0) as usize & (SLOTS - 1)
    }

    // The number of the style `key`, the same until [`Self::clear`] while
    // draws use no more styles than the table keeps.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn style(&mut self, key: GlyphStyleKey) -> GlyphStyle {
        for (held, style) in &self.styles {
            if held.matches_style(&key) {
                return *style;
            }
        }
        self.add_style(key)
    }

    pub(super) fn style_key(&self, style: GlyphStyle) -> Option<GlyphStyleKey> {
        self.styles
            .iter()
            .find(|(_, held)| *held == style)
            .map(|(key, _)| *key)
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

    // Emits a plain horizontal run directly from the borrowed slot table,
    // keeping bounds in registers across the run. Truncates `quads` and
    // returns `false` on any table miss or slow x.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn try_write_plain_run(
        &self,
        (style, color): (GlyphStyle, GlyphColor),
        (glyphs, scale, fixed_y): (PlainRunGlyphs<'_>, f32, i32),
        origin: [f32; 2],
        (quads, bounds): (&mut Vec<GlyphInstance>, &mut GlyphRunBounds),
        mut on_slot: impl FnMut(usize),
    ) -> bool {
        let Some(slots) = self.slots.as_deref() else {
            return false;
        };
        let run_start = quads.len();
        let style_base = style.0.wrapping_mul(STYLE_STRIDE);
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_ink_y = i32::MAX;
        let mut max_ink_y = i32::MIN;
        for (glyph, x_px) in glyphs {
            let index = style_base.wrapping_add(glyph.0) as usize & (SLOTS - 1);
            let slot = &slots[index];
            if slot.style != style || slot.glyph != glyph {
                quads.truncate(run_start);
                return false;
            }
            on_slot(index);
            let place = &slot.place;
            if !place.is_empty() {
                let Some(x) = whole::try_round_to_i32_fast(x_px * scale) else {
                    quads.truncate(run_start);
                    return false;
                };
                min_x = min_x.min(x + i32::from(place.ink_left));
                max_x = max_x.max(x + i32::from(place.ink_right));
                min_ink_y = min_ink_y.min(i32::from(place.ink_top));
                max_ink_y = max_ink_y.max(i32::from(place.ink_bottom));
                quads.push(place.instance([x, fixed_y], origin, color));
            }
        }
        if min_x <= max_x {
            bounds.add_box([min_x, fixed_y + min_ink_y], [max_x, fixed_y + max_ink_y]);
        }
        true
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
            .find(|(held, _)| held.matches_style(&key))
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
