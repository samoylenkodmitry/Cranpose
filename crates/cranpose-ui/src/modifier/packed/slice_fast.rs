// Fast slice extraction directly from `Packed` words for common single-background chains.

use super::{
    BackgroundEncoding, Color, OP_BITS, OP_MASK, Packed, PackedColor, SUB_BITS, SUB_MASK,
    TAG_TABLE, Tag, WORD_LEN,
};

// Extracts `(color, uniform_radius_or_nan, bg_layout_ordinal)` when `packed`
// contains exactly one background (either `Srgb8` or full `Color`) with zero
// preceding padding, optional uniform non-NaN corner radius, and no
// clip-to-bounds. Returns `None` for any general case.
#[inline]
pub(super) fn try_single_background(packed: &Packed) -> Option<(PackedColor, f32, u32)> {
    let mut ops_bits = packed.meta();
    let mut word_offset = 0usize;
    let mut layout_ordinal = 0u32;
    let mut bg: Option<(PackedColor, u32)> = None;
    let mut radius = f32::NAN;

    while ops_bits != 0 {
        let code = (ops_bits & OP_MASK) as usize;
        ops_bits >>= OP_BITS;
        let tag = TAG_TABLE[code >> SUB_BITS]?;
        let sub = u8::try_from(code & usize::from(SUB_MASK)).unwrap_or(0);
        let count = WORD_LEN[code] as usize;
        let words = packed.words.get(word_offset..word_offset + count)?;
        word_offset += count;

        match tag {
            Tag::Background => {
                if bg.is_some() {
                    return None;
                }
                let color = match BackgroundEncoding::from_sub(sub) {
                    BackgroundEncoding::Srgb8 => PackedColor::Srgb8(words[0].to_le_bytes()),
                    BackgroundEncoding::Full => PackedColor::Full(Color(
                        f32::from_bits(words[0]),
                        f32::from_bits(words[1]),
                        f32::from_bits(words[2]),
                        f32::from_bits(words[3]),
                    )),
                };
                bg = Some((color, layout_ordinal));
            }
            Tag::Corner => {
                if sub != 0 {
                    return None;
                }
                let r = f32::from_bits(words[0]);
                if r.is_nan() {
                    return None;
                }
                radius = r;
            }
            Tag::ClipToBounds => return None,
            Tag::Padding => {
                bg?;
                layout_ordinal += 1;
            }
            Tag::Size
            | Tag::Offset
            | Tag::FractionalOffset
            | Tag::FillFull
            | Tag::FillFraction
            | Tag::Intrinsic => {
                layout_ordinal += 1;
            }
            Tag::Weight | Tag::Alignment => {}
        }
    }

    let (color, ordinal) = bg?;
    Some((color, radius, ordinal))
}
