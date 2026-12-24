// Fast slice extraction directly from `Packed` words for common single-background chains.

use super::{BackgroundEncoding, OP_BITS, OP_MASK, Packed, SUB_BITS, TAG_TABLE, Tag, WORD_LEN};

const BG_SRGB8_CODE: usize = Tag::Background.code(BackgroundEncoding::Srgb8 as u8) as usize;
const CORNER_UNIFORM_CODE: usize = Tag::Corner.code(0) as usize;

// Extracts `(srgb8_color, uniform_radius_or_nan, bg_layout_ordinal)` when
// `packed` contains exactly one sRGB8 background with zero preceding padding,
// optional uniform non-NaN corner radius, and no clip-to-bounds. Returns `None`
// for any general or HDR case.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn try_single_background(packed: &Packed) -> Option<([u8; 4], f32, u32)> {
    let mut ops_bits = packed.meta();
    if ops_bits == BG_SRGB8_CODE as u32 {
        return Some((packed.words[0].to_le_bytes(), f32::NAN, 0));
    }
    let mut word_offset = 0usize;
    let mut layout_ordinal = 0u32;
    let mut bg_color: Option<[u8; 4]> = None;
    let mut bg_ordinal = 0u32;
    let mut radius = f32::NAN;

    while ops_bits != 0 {
        let code = (ops_bits & OP_MASK) as usize;
        ops_bits >>= OP_BITS;
        let tag = TAG_TABLE[code >> SUB_BITS]?;

        match tag {
            Tag::Background => {
                if bg_color.is_some() || code != BG_SRGB8_CODE {
                    return None;
                }
                bg_color = Some(packed.words.get(word_offset)?.to_le_bytes());
                bg_ordinal = layout_ordinal;
            }
            Tag::Corner => {
                if code != CORNER_UNIFORM_CODE {
                    return None;
                }
                let r = f32::from_bits(*packed.words.get(word_offset)?);
                if r.is_nan() {
                    return None;
                }
                radius = r;
            }
            Tag::ClipToBounds => return None,
            Tag::Padding => {
                bg_color?;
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
        word_offset += WORD_LEN[code] as usize;
    }

    Some((bg_color?, radius, bg_ordinal))
}
