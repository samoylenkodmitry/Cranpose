// The red and the blue byte of a pixel, or the green and the alpha byte, each
// in a half of a word.
pub(crate) const HALVES: u32 = 0x00FF_00FF;

/// Draws a straight-alpha byte pixel over `dst`, source over, with the bytes
/// a float blend would work out. Each channel is the rational
/// `(s * a + d * (255 - a)) / 255` rounded: its fraction is a multiple of
/// 1/255, never one half, and the float error stays far below that gap, so
/// whole numbers round it the same way.
pub fn blend_byte_pixel(dst: &mut [u8; 4], src: [u8; 4]) {
    let alpha = u32::from(src[3]);
    match alpha {
        0 => {}
        255 => *dst = src,
        _ => {
            let source = u32::from_le_bytes([src[0], src[1], src[2], 255]);
            let under = u32::from_le_bytes(*dst);
            let even = mix_halves(source & HALVES, under & HALVES, alpha);
            let odd = mix_halves((source >> 8) & HALVES, (under >> 8) & HALVES, alpha);
            *dst = (even | (odd << 8)).to_le_bytes();
        }
    }
}

// Two channels of `blend_byte_pixel`, each in a half of a word: `source` at
// `alpha` over `under`.
#[inline]
pub(crate) const fn mix_halves(source: u32, under: u32, alpha: u32) -> u32 {
    // A half stays at or below 255 * 255 + 127, so none reaches the other, and
    // below 65535 `(v + 1 + (v >> 8)) >> 8` is `v / 255`.
    let sum = source * alpha + under * (255 - alpha) + 0x007F_007F;
    ((sum + 0x0001_0001 + ((sum >> 8) & HALVES)) >> 8) & HALVES
}
