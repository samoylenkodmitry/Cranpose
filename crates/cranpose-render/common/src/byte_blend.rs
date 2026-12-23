/// Draws a straight-alpha byte pixel over `dst`, source over, with the bytes
/// a float blend would work out. Each channel is the rational
/// `(s * a + d * (255 - a)) / 255` rounded: its fraction is a multiple of
/// 1/255, never one half, and the float error stays far below that gap, so
/// whole numbers round it the same way.
pub fn blend_byte_pixel(dst: &mut [u8; 4], src: [u8; 4]) {
    match src[3] {
        0 => {}
        255 => *dst = src,
        alpha => {
            let [red, green, blue, _] = src;
            let (source, under) = (
                u32::from_le_bytes([red, green, blue, 255]),
                u32::from_le_bytes(*dst),
            );
            let red_blue = mix_two(source & EVEN, under & EVEN, alpha);
            let green_alpha = mix_two((source >> 8) & EVEN, (under >> 8) & EVEN, alpha);
            *dst = (red_blue | (green_alpha << 8)).to_le_bytes();
        }
    }
}

// The bytes of a word that `mix_two` works on.
const EVEN: u32 = 0x00FF_00FF;

// Two channels of `blend_byte_pixel` in one word, 16 bits apart: `source` at
// `alpha` over `under`. The sum of a channel stays below 65,535, where
// `(sum + 1 + (sum >> 8)) >> 8` is `sum / 255` and no channel carries into
// the other. A processor without vector instructions mixes two at once so.
#[inline]
pub(crate) fn mix_two(source: u32, under: u32, alpha: u8) -> u32 {
    const HALF: u32 = 0x007F_007F;
    const ONE: u32 = 0x0001_0001;
    let alpha = u32::from(alpha);
    let sum = source * alpha + under * (255 - alpha) + HALF;
    ((sum + ONE + ((sum >> 8) & EVEN)) >> 8) & EVEN
}
