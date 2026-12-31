// Fast slice extraction directly from packed chain words for common
// single-background chains (both sRGB8 and full-f32 colors).

use super::{BackgroundEncoding, Color, OP_BITS, OP_MASK, Packed, SUB_BITS, Tag, WORD_LEN};

const BG_SRGB8_CODE: u32 = Tag::Background.code(BackgroundEncoding::Srgb8 as u8);
const BG_FULL_CODE: u32 = Tag::Background.code(BackgroundEncoding::Full as u8);
const CORNER_UNIFORM_CODE: u32 = Tag::Corner.code(0);

const BG_NO_RADIUS_U8: u8 = 0xF;

// Byte 3 of `words[7]` caches the single-background layout computed once in
// `Packed::to_chain_words`:
// - `0`: not a fast-encoded single background (falls back to general slices)
// - `bits 0..2`: radius position (`1` none, `2` immediately after color, `3` immediately before color)
// - `bit 2`: full-f32 color (`0` sRGB8, `1` full f32)
// - `bits 3..6`: `color_word` (`0..=6`)
// - `bits 6..8`: `ordinal` (`0..=3`; `0` guarantees no offset modifier so the rect is `Rect::from_size`)
const RADIUS_TAG_NONE: u8 = 1;
const RADIUS_TAG_AFTER: u8 = 2;
const RADIUS_TAG_BEFORE: u8 = 3;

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

#[inline]
const fn has_background_op(ops_bits: u32) -> bool {
    const BG_TAG: u32 = Tag::Background as u32;
    ((ops_bits >> SUB_BITS) & 0xF) == BG_TAG
        || ((ops_bits >> (OP_BITS + SUB_BITS)) & 0xF) == BG_TAG
        || ((ops_bits >> (2 * OP_BITS + SUB_BITS)) & 0xF) == BG_TAG
        || ((ops_bits >> (3 * OP_BITS + SUB_BITS)) & 0xF) == BG_TAG
}

#[inline]
fn fast_single_bg_tag(words: &[u32; 7], ops_bits: u32) -> Option<u8> {
    if ops_bits == BG_SRGB8_CODE {
        return Some(RADIUS_TAG_NONE);
    }
    if ops_bits == BG_FULL_CODE {
        return Some((1 << 2) | RADIUS_TAG_NONE);
    }
    const LOW3_MASK: u32 = (1 << (3 * OP_BITS)) - 1;
    if (ops_bits & LOW3_MASK) == SIZE_BG_CORNER {
        let tail = ops_bits >> (3 * OP_BITS);
        if tail == 0
            || tail == Packed::CODE_PADDING_UNIFORM
            || tail == Packed::CODE_PADDING_SYMMETRIC
        {
            return Some(if f32::from_bits(words[3]).is_nan() {
                0
            } else {
                encode_bg_tag(false, 2, 3, 1)
            });
        }
    }
    None
}

// Precomputes byte 3 of `words[7]` once when a packed chain is stored.
#[inline]
pub(super) fn single_bg_tag_for_packed(words: &[u32; 7], ops_bits: u32) -> u8 {
    if let Some(tag) = fast_single_bg_tag(words, ops_bits) {
        return tag;
    }
    single_bg_tag_for_packed_slow(words, ops_bits)
}

#[cold]
#[inline(never)]
fn single_bg_tag_for_packed_slow(words: &[u32; 7], mut ops_bits: u32) -> u8 {
    if ops_bits <= OP_MASK || !has_background_op(ops_bits) {
        return 0;
    }
    let mut word_offset = 0u8;
    let mut layout_ordinal = 0u8;
    let mut has_offset = false;
    let mut bg: Option<(bool, u8, u8)> = None;
    let mut radius_word = BG_NO_RADIUS_U8;

    const TAG_BG: u32 = Tag::Background as u32;
    const TAG_CORNER: u32 = Tag::Corner as u32;
    const TAG_CLIP: u32 = Tag::ClipToBounds as u32;
    const TAG_PADDING: u32 = Tag::Padding as u32;
    const TAG_WEIGHT: u32 = Tag::Weight as u32;
    const TAG_ALIGNMENT: u32 = Tag::Alignment as u32;
    const TAG_OFFSET: u32 = Tag::Offset as u32;
    const TAG_FRAC_OFFSET: u32 = Tag::FractionalOffset as u32;
    const TAG_SIZE: u32 = Tag::Size as u32;
    const TAG_FILL_FULL: u32 = Tag::FillFull as u32;
    const TAG_FILL_FRAC: u32 = Tag::FillFraction as u32;
    const TAG_INTRINSIC: u32 = Tag::Intrinsic as u32;
    while ops_bits != 0 {
        let code = ops_bits & OP_MASK;
        ops_bits >>= OP_BITS;
        match code >> SUB_BITS {
            TAG_BG => {
                if bg.is_some() {
                    return 0;
                }
                let Some(is_full) = background_is_full(code, word_offset) else {
                    return 0;
                };
                bg = Some((is_full, word_offset, layout_ordinal));
            }
            TAG_CORNER => {
                let Some(word) = uniform_corner_word(words, code, word_offset) else {
                    return 0;
                };
                radius_word = word;
            }
            TAG_CLIP => return 0,
            TAG_PADDING => {
                if bg.is_none() {
                    return 0;
                }
                layout_ordinal += 1;
            }
            TAG_WEIGHT | TAG_ALIGNMENT => {}
            TAG_OFFSET | TAG_FRAC_OFFSET => {
                has_offset = true;
                layout_ordinal += 1;
            }
            TAG_SIZE | TAG_FILL_FULL | TAG_FILL_FRAC | TAG_INTRINSIC => {
                layout_ordinal += 1;
            }
            _ => return 0,
        }
        word_offset += WORD_LEN[code as usize];
    }

    let Some((is_full, color_word, ordinal)) = bg else {
        return 0;
    };
    // An offset after a background shifts coordinator 0's origin, so keep
    // `ordinal == 0` meaning `Rect::from_size` with zero coordinator lookup.
    if ordinal == 0 && has_offset {
        return 0;
    }
    encode_bg_tag(is_full, color_word, radius_word, ordinal)
}

#[inline]
pub(crate) const fn has_single_background(words: &[u32; 8]) -> bool {
    (words[7] >> 24) != 0
}

#[inline]
pub(crate) const fn bg_is_full(words: &[u32; 8]) -> bool {
    ((words[7] >> 24) & 0b100) != 0
}

#[inline]
const fn bg_color_word(words: &[u32; 8]) -> usize {
    (((words[7] >> 24) >> 3) & 0b111) as usize
}

#[inline]
pub(crate) fn decode_bg_srgb(words: &[u32; 8]) -> [u8; 4] {
    words[bg_color_word(words).min(6)].to_le_bytes()
}

#[inline]
pub(crate) fn decode_bg_color(words: &[u32; 8]) -> Color {
    let idx = bg_color_word(words);
    if bg_is_full(words)
        && let Some(&[r, g, b, a]) = words.get(idx..idx + 4)
    {
        return Color(
            f32::from_bits(r),
            f32::from_bits(g),
            f32::from_bits(b),
            f32::from_bits(a),
        );
    }
    let [r, g, b, a] = decode_bg_srgb(words);
    Color::from_rgba_u8(r, g, b, a)
}

#[inline]
pub(crate) fn decode_bg_radius(words: &[u32; 8]) -> Option<f32> {
    let tag = words[7] >> 24;
    let color_word = ((tag >> 3) & 0b111) as usize;
    let idx = match tag & 0b11 {
        1 => return None,
        2 => color_word + if (tag & 0b100) != 0 { 4 } else { 1 },
        _ => color_word.saturating_sub(1),
    };
    (idx < 7).then(|| f32::from_bits(words[idx]))
}

#[inline]
pub(crate) const fn decode_bg_ordinal(words: &[u32; 8]) -> usize {
    (words[7] >> 30) as usize
}

#[derive(Clone, Copy)]
pub(crate) struct FixedSizeLayout {
    pub width: f32,
    pub height: f32,
    pub padding: Option<(std::num::NonZeroU8, f32, f32)>,
}

const SIZE_BG_CORNER: u32 =
    Packed::CODE_SIZE_EXACT | (BG_SRGB8_CODE << OP_BITS) | (CORNER_UNIFORM_CODE << (2 * OP_BITS));

#[inline]
pub(super) fn fixed_size_or_padding_layout(
    words: &[u32; 7],
    ops_bits: u32,
) -> Option<FixedSizeLayout> {
    const SIZE_PAD_UNIFORM: u32 =
        Packed::CODE_SIZE_EXACT | (Packed::CODE_PADDING_UNIFORM << OP_BITS);
    const SIZE_PAD_SYMMETRIC: u32 =
        Packed::CODE_SIZE_EXACT | (Packed::CODE_PADDING_SYMMETRIC << OP_BITS);
    const SIZE_BG_CORNER_PAD_U: u32 =
        SIZE_BG_CORNER | (Packed::CODE_PADDING_UNIFORM << (3 * OP_BITS));
    const SIZE_BG_CORNER_PAD_S: u32 =
        SIZE_BG_CORNER | (Packed::CODE_PADDING_SYMMETRIC << (3 * OP_BITS));
    const PAD_1: std::num::NonZeroU8 = std::num::NonZeroU8::MIN;
    const PAD_3: std::num::NonZeroU8 = std::num::NonZeroU8::new(3).expect("non-zero padding index");

    let padding = match ops_bits {
        Packed::CODE_SIZE_EXACT | SIZE_BG_CORNER => None,
        SIZE_PAD_UNIFORM => Some((PAD_1, words[2], words[2])),
        SIZE_PAD_SYMMETRIC => Some((PAD_1, words[2], words[3])),
        SIZE_BG_CORNER_PAD_U => Some((PAD_3, words[4], words[4])),
        SIZE_BG_CORNER_PAD_S => Some((PAD_3, words[4], words[5])),
        _ => return None,
    }
    .map(|(index, h, v)| (index, f32::from_bits(h), f32::from_bits(v)));
    Some(FixedSizeLayout {
        width: f32::from_bits(words[0]),
        height: f32::from_bits(words[1]),
        padding,
    })
}
