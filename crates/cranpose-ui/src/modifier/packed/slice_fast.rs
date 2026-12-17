// Fast slice extraction directly from `Packed` words for common single-background chains.

use super::{
    BackgroundEncoding, OP_BITS, OP_MASK, Packed, SUB_BITS, SUB_MASK, TAG_TABLE, Tag, WORD_LEN,
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "fast packed slice query in its own submodule to stay under file size budget"
)]
impl Packed {
    // Extracts `(srgb8, uniform_radius_or_nan, bg_layout_ordinal)` when this packed chain
    // contains exactly one sRGB8 background with zero preceding padding, optional uniform
    // non-NaN corner radius, and no clip-to-bounds. Returns `None` for any general case.
    #[inline]
    pub(crate) fn try_single_srgb_background(&self) -> Option<([u8; 4], f32, usize)> {
        let mut ops_bits = self.meta();
        let mut word_offset = 0usize;
        let mut layout_ordinal = 0usize;
        let mut bg: Option<([u8; 4], usize)> = None;
        let mut radius = f32::NAN;

        while ops_bits != 0 {
            let code = (ops_bits & OP_MASK) as usize;
            ops_bits >>= OP_BITS;
            let tag = TAG_TABLE[code >> SUB_BITS]?;
            let sub = u8::try_from(code & usize::from(SUB_MASK)).unwrap_or(0);
            let count = WORD_LEN[code] as usize;
            let words = self.words.get(word_offset..word_offset + count)?;
            word_offset += count;

            match tag {
                Tag::Background => {
                    if bg.is_some()
                        || !matches!(BackgroundEncoding::from_sub(sub), BackgroundEncoding::Srgb8)
                    {
                        return None;
                    }
                    bg = Some((words[0].to_le_bytes(), layout_ordinal));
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
                    if bg.is_none() {
                        return None;
                    }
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
}
