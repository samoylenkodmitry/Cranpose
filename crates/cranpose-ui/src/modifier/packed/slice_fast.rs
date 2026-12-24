// Fast slice extraction directly from packed chain words for common
// single-background chains (both sRGB8 and full-f32 colors).

use cranpose_foundation::NodeCapabilities;

use super::{
    BackgroundEncoding, Color, OP_BITS, OP_MASK, Packed, SUB_BITS, TAG_TABLE, Tag, WORD_LEN,
};

const BG_SRGB8_CODE: u32 = Tag::Background.code(BackgroundEncoding::Srgb8 as u8);
const BG_FULL_CODE: u32 = Tag::Background.code(BackgroundEncoding::Full as u8);
const CORNER_UNIFORM_CODE: u32 = Tag::Corner.code(0);

const BG_COLOR_WORD_MASK: u32 = 0x7;
const BG_RADIUS_WORD_SHIFT: u32 = 4;
const BG_RADIUS_WORD_MASK: u32 = 0xF;
const BG_NO_RADIUS_U8: u8 = 0xF;
const BG_NO_RADIUS: u32 = 0xF;
const BG_ORDINAL_SHIFT: u32 = 8;
const BG_ORDINAL_MASK: u32 = 0xFFFF;
const BG_FULL_COLOR_BIT: u32 = 1 << 31;

// Byte 3 of `words[7]` caches the single-background layout computed once in
// `Packed::to_chain_words`:
// - `0`: not a fast-encoded single background (falls back to general slices)
// - `bits 0..2`: radius position (`1` none, `2` immediately after color, `3` immediately before color)
// - `bit 2`: full-f32 color (`0` sRGB8, `1` full f32)
// - `bits 3..6`: `color_word` (`0..=6`)
// - `bits 6..8`: `ordinal` (`0..=3`)
const RADIUS_TAG_NONE: u8 = 1;
const RADIUS_TAG_AFTER: u8 = 2;
const RADIUS_TAG_BEFORE: u8 = 3;

#[inline]
const fn pack_bg_meta(is_full: bool, color_word: u32, radius_word: u32, ordinal: u32) -> u32 {
    (if is_full { BG_FULL_COLOR_BIT } else { 0 })
        | (color_word & BG_COLOR_WORD_MASK)
        | ((radius_word & BG_RADIUS_WORD_MASK) << BG_RADIUS_WORD_SHIFT)
        | ((ordinal & BG_ORDINAL_MASK) << BG_ORDINAL_SHIFT)
}

#[inline]
const fn background_is_full(code: u32, word_offset: u8) -> Option<bool> {
    if code == BG_SRGB8_CODE && word_offset < 7 {
        Some(false)
    } else if code == BG_FULL_CODE && word_offset + 4 <= 7 {
        Some(true)
    } else {
        None
    }
}

#[inline]
fn uniform_corner_word(words: &[u32; 7], code: u32, word_offset: u8) -> Option<u8> {
    if code != CORNER_UNIFORM_CODE || word_offset >= 7 {
        return None;
    }
    (!f32::from_bits(words[usize::from(word_offset)]).is_nan()).then_some(word_offset)
}

#[inline]
const fn encode_bg_tag(is_full: bool, color_word: u8, radius_word: u8, ordinal: u8) -> u8 {
    let bg_words = if is_full { 4 } else { 1 };
    let radius_tag = if radius_word == BG_NO_RADIUS_U8 {
        RADIUS_TAG_NONE
    } else if radius_word == color_word + bg_words {
        RADIUS_TAG_AFTER
    } else if color_word > 0 && radius_word == color_word - 1 {
        RADIUS_TAG_BEFORE
    } else {
        return 0;
    };
    if ordinal > 3 {
        return 0;
    }
    let full_bit = if is_full { 1 << 2 } else { 0 };
    (ordinal << 6) | (color_word << 3) | full_bit | radius_tag
}

// Precomputes byte 3 of `words[7]` once when a packed chain is stored.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn single_bg_tag_for_packed(words: &[u32; 7], mut ops_bits: u32) -> u8 {
    if ops_bits == BG_SRGB8_CODE {
        return RADIUS_TAG_NONE;
    }
    if ops_bits == BG_FULL_CODE {
        return (1 << 2) | RADIUS_TAG_NONE;
    }
    if !Packed::capabilities_of_meta(ops_bits).intersects(NodeCapabilities::DRAW) {
        return 0;
    }
    let mut word_offset = 0u8;
    let mut layout_ordinal = 0u8;
    let mut bg: Option<(bool, u8, u8)> = None;
    let mut radius_word = BG_NO_RADIUS_U8;

    while ops_bits != 0 {
        let code = ops_bits & OP_MASK;
        ops_bits >>= OP_BITS;
        let Some(tag) = TAG_TABLE[(code >> SUB_BITS) as usize] else {
            return 0;
        };

        match tag {
            Tag::Background => {
                if bg.is_some() {
                    return 0;
                }
                let Some(is_full) = background_is_full(code, word_offset) else {
                    return 0;
                };
                bg = Some((is_full, word_offset, layout_ordinal));
            }
            Tag::Corner => {
                let Some(word) = uniform_corner_word(words, code, word_offset) else {
                    return 0;
                };
                radius_word = word;
            }
            Tag::ClipToBounds => return 0,
            Tag::Padding => {
                if bg.is_none() {
                    return 0;
                }
                layout_ordinal += 1;
            }
            Tag::Weight | Tag::Alignment => {}
            Tag::Size
            | Tag::Offset
            | Tag::FractionalOffset
            | Tag::FillFull
            | Tag::FillFraction
            | Tag::Intrinsic => {
                layout_ordinal += 1;
            }
        }
        word_offset += WORD_LEN[code as usize];
    }

    let Some((is_full, color_word, ordinal)) = bg else {
        return 0;
    };
    encode_bg_tag(is_full, color_word, radius_word, ordinal)
}

// Extracts packed single-background metadata directly from raw chain words
// when the packed chain contains exactly one background (sRGB8 or full f32)
// with zero preceding padding, optional adjacent uniform non-NaN corner radius,
// and no clip-to-bounds.
#[inline]
pub(crate) fn try_single_background_meta(words: &[u32; 8]) -> Option<u32> {
    let tag = words[7] >> 24;
    if tag == 0 {
        return None;
    }
    let radius_tag = tag & 0b11;
    let is_full = (tag & 0b100) != 0;
    let color_word = (tag >> 3) & 0b111;
    let ordinal = tag >> 6;
    let radius_word = match radius_tag {
        1 => BG_NO_RADIUS,
        2 => color_word + if is_full { 4 } else { 1 },
        _ => color_word.saturating_sub(1),
    };
    Some(pack_bg_meta(is_full, color_word, radius_word, ordinal))
}

#[inline]
pub(crate) const fn bg_is_full(meta: u32) -> bool {
    (meta & BG_FULL_COLOR_BIT) != 0
}

#[inline]
pub(crate) fn decode_bg_srgb(words: &[u32; 8], meta: u32) -> [u8; 4] {
    let idx = ((meta & BG_COLOR_WORD_MASK) as usize).min(6);
    words[idx].to_le_bytes()
}

#[inline]
pub(crate) fn decode_bg_color(words: &[u32; 8], meta: u32) -> Color {
    let idx = (meta & BG_COLOR_WORD_MASK) as usize;
    if bg_is_full(meta)
        && let Some(&[r, g, b, a]) = words.get(idx..idx + 4)
    {
        return Color(
            f32::from_bits(r),
            f32::from_bits(g),
            f32::from_bits(b),
            f32::from_bits(a),
        );
    }
    let [r, g, b, a] = decode_bg_srgb(words, meta);
    Color::from_rgba_u8(r, g, b, a)
}

#[inline]
pub(crate) fn decode_bg_radius(words: &[u32; 8], meta: u32) -> Option<f32> {
    let idx = ((meta >> BG_RADIUS_WORD_SHIFT) & BG_RADIUS_WORD_MASK) as usize;
    (idx < 7).then(|| f32::from_bits(words[idx]))
}

#[inline]
pub(crate) const fn decode_bg_ordinal(meta: u32) -> usize {
    ((meta >> BG_ORDINAL_SHIFT) & BG_ORDINAL_MASK) as usize
}
