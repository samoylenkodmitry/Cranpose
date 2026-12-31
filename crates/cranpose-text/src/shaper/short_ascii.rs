use harfrust::{Direction, Feature, Script as ShapingScript, Tag};

use super::{PlanAsk, Shaper, ShapingFace};
#[cfg(feature = "whole-advances")]
use crate::plain_chars::PlainChar;
use crate::{
    font::{FontStyle, FontWeight},
    laid_glyphs::{CompactGlyph, INLINE_GLYPHS, LaidGlyphs},
    plain_chars::{CachedShortAscii, PairFit},
    script::Script,
    text_layout::font_units,
    typeface::Typeface,
};

// Shaped and packed inline result for a short (1..=6 byte) printable ASCII run
// without whole-advance rounding.
pub(crate) struct ShortPackedAscii {
    pub(crate) glyphs: LaidGlyphs,
    pub(crate) widest: f32,
    pub(crate) len: u8,
    pub(crate) inks_out: bool,
}

// Shaped result for a short (1..=6 byte) printable ASCII run that needs
// `whole-advances` rounding before packing.
#[cfg(feature = "whole-advances")]
pub(crate) struct ShortShapedAscii {
    pub(crate) glyph_ids: [u16; INLINE_GLYPHS],
    pub(crate) own_advances: [i32; INLINE_GLYPHS],
    pub(crate) kerns: [i32; INLINE_GLYPHS],
    pub(crate) unsafe_before: u8,
    pub(crate) len: u8,
    pub(crate) inks_out: bool,
}

pub(crate) const IDENTITY_CLUSTERS: [u8; INLINE_GLYPHS] = [0, 1, 2, 3, 4, 5];

// Accumulates inline `CompactGlyph`s, advance-range overflow bits, and
// cumulative logical width for a short plain ASCII run.
pub(crate) struct ShortAsciiPacker {
    compact: [CompactGlyph; INLINE_GLYPHS],
    overflow: u32,
    widest: f32,
    scale: f32,
}

impl ShortAsciiPacker {
    #[inline]
    pub(crate) const fn new(scale: f32) -> Self {
        Self {
            compact: [CompactGlyph::ZERO; INLINE_GLYPHS],
            overflow: 0,
            widest: 0.0,
            scale,
        }
    }

    #[inline]
    pub(crate) fn push(&mut self, index: usize, glyph: u16, advance: i32, unsafe_flag: u32) {
        self.overflow |= CompactGlyph::advance_overflow_bits(advance);
        self.compact[index] = CompactGlyph::pack_plain_bits(glyph, advance, unsafe_flag);
        self.widest += font_units(advance) * self.scale;
    }

    #[inline]
    pub(crate) fn finish(self, len: u8) -> Option<ShortPackedAscii> {
        if self.overflow >> 15 != 0 || self.widest.to_bits() != 0.0_f32.max(self.widest).to_bits() {
            return None;
        }
        Some(ShortPackedAscii {
            glyphs: LaidGlyphs::from_inline(self.compact, IDENTITY_CLUSTERS, len),
            widest: self.widest,
            len,
            inks_out: false,
        })
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "short plain ASCII shaper helpers live in their own submodule"
)]
impl Shaper {
    #[inline]
    pub(crate) fn plan_epoch(&self) -> usize {
        self.plan_epoch
    }

    // Resolves or creates the LTR default-feature plain plan for `(typeface,
    // weight, style, script)` and returns `(plan_epoch, face_index, plain_index)`.
    pub(crate) fn plain_ltr_plan(
        &mut self,
        typeface: &Typeface,
        weight: FontWeight,
        style: FontStyle,
        script: Script,
    ) -> Option<(usize, usize, usize)> {
        let face = self.face(typeface, weight, style);
        let asked = PlanAsk {
            rtl: false,
            script: script.tag(),
        };
        let plan = match self.faces[face].last.filter(|last| last.0 == asked) {
            Some((_, plan)) => plan,
            None => {
                let shaping_script = ShapingScript::from_iso15924_tag(Tag::new(&script.tag()));
                self.features.clear();
                self.features.push(Feature::new(Tag::new(b"trak"), 0, ..));
                let plan = self.plan(face, Direction::LeftToRight, shaping_script, None);
                self.faces[face].last = Some((asked, plan));
                self.uses[face].used = self.made;
                plan
            }
        };
        let plain = self.faces[face].plans[plan].plain?;
        Some((self.plan_epoch, face, plain))
    }

    // Shapes and packs a short (1..=6 byte) printable ASCII run directly into
    // inline `LaidGlyphs` in a single pass when whole-advance rounding is off.
    #[inline]
    pub(crate) fn shape_short_ascii_packed(
        &mut self,
        (face_index, plain_index): (usize, usize),
        typeface: &Typeface,
        bytes: &[u8],
        scale: f32,
    ) -> Option<ShortPackedAscii> {
        self.uses[face_index].used = self.made;
        if let Some(chars) = self.faces[face_index].plain[plain_index].chars_ref() {
            match chars.shape_short_ascii_cached(bytes, scale) {
                CachedShortAscii::Packed(packed) => return Some(packed),
                CachedShortAscii::Joins => return None,
                CachedShortAscii::Miss => {}
            }
        }
        self.shape_short_ascii_packed_slow((face_index, plain_index), typeface, bytes, scale)
    }

    #[cold]
    #[inline(never)]
    fn shape_short_ascii_packed_slow(
        &mut self,
        (face_index, plain_index): (usize, usize),
        typeface: &Typeface,
        bytes: &[u8],
        scale: f32,
    ) -> Option<ShortPackedAscii> {
        let (&first, rest) = bytes.split_first()?;
        if bytes.len() > INLINE_GLYPHS {
            return None;
        }
        let len = u8::try_from(bytes.len()).ok()?;
        let ShapingFace { font, plain, .. } = &mut self.faces[face_index];
        let (lookup, chars) = plain[plain_index].lookup_and_chars(font, typeface);
        let read = |ch| lookup.char_glyph(ch);
        let mut prev = chars.ascii_byte(first, &read)?;
        let mut prev_adv = i32::from(prev.advance());
        let mut prev_unsafe = 0u32;
        let mut packer = ShortAsciiPacker::new(scale);
        for (index, &byte) in rest.iter().enumerate() {
            let cur = chars.ascii_byte(byte, &read)?;
            let mut next_unsafe = 0u32;
            if prev.pairs() {
                match lookup.pair_fit(chars, prev, cur) {
                    PairFit::Joins => return None,
                    PairFit::Kern(0) => {}
                    PairFit::Kern(kern) => {
                        prev_adv += kern;
                        next_unsafe = 1 << 31;
                    }
                }
            }
            packer.push(index, prev.glyph(), prev_adv, prev_unsafe);
            prev = cur;
            prev_adv = i32::from(cur.advance());
            prev_unsafe = next_unsafe;
        }
        packer.push(rest.len(), prev.glyph(), prev_adv, prev_unsafe);
        let mut packed = packer.finish(len)?;
        packed.inks_out = chars.take_inked();
        Some(packed)
    }

    // Shapes a short (1..=6 byte) printable ASCII run into stack arrays for
    // `whole-advances` rounding, returning `None` if any char or pair is non-plain.
    #[cfg(feature = "whole-advances")]
    #[inline]
    pub(crate) fn shape_short_ascii(
        &mut self,
        (face_index, plain_index): (usize, usize),
        typeface: &Typeface,
        bytes: &[u8],
    ) -> Option<ShortShapedAscii> {
        let len = u8::try_from(bytes.len()).ok()?;
        if bytes.is_empty() || bytes.len() > INLINE_GLYPHS {
            return None;
        }
        self.uses[face_index].used = self.made;
        let ShapingFace { font, plain, .. } = &mut self.faces[face_index];
        let (lookup, chars) = plain[plain_index].lookup_and_chars(font, typeface);
        let read = |ch| lookup.char_glyph(ch);
        let mut glyph_ids = [0u16; INLINE_GLYPHS];
        let mut own_advances = [0i32; INLINE_GLYPHS];
        let mut kerns = [0i32; INLINE_GLYPHS];
        let mut unsafe_before = 0u8;
        let mut previous: Option<PlainChar> = None;
        for (index, &byte) in bytes.iter().enumerate() {
            let cur = chars.ascii_byte(byte, &read)?;
            if let Some(before) = previous
                && before.pairs()
            {
                match lookup.pair_fit(chars, before, cur) {
                    PairFit::Joins => return None,
                    PairFit::Kern(0) => {}
                    PairFit::Kern(kern) => {
                        kerns[index - 1] = kern;
                        unsafe_before |= 1u8 << index;
                    }
                }
            }
            previous = Some(cur);
            glyph_ids[index] = cur.glyph();
            own_advances[index] = i32::from(cur.advance());
        }
        Some(ShortShapedAscii {
            glyph_ids,
            own_advances,
            kerns,
            unsafe_before,
            len,
            inks_out: chars.take_inked(),
        })
    }
}
