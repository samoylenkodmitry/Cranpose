// The bytes that a straight-alpha color leaves over a pixel of bytes and over a
// pixel of 16 bits.

use cranpose_render_common::rgb565::{GlyphPixel, Rgb565, Rgb565Be, Rgb565Le};

const SOURCES: [u8; 8] = [0, 1, 63, 127, 128, 200, 254, 255];

// `source` at `alpha` over `under`, rounded.
fn mixed(source: u8, under: u8, alpha: u8) -> u8 {
    let (source, under, alpha) = (u32::from(source), u32::from(under), u32::from(alpha));
    let parts = source * alpha + under * (255 - alpha);
    u8::try_from((2 * parts + 255) / 510).expect("a share of two bytes is a byte")
}

#[test]
fn each_channel_of_a_blend_is_the_rounded_share_of_both_colors() {
    for alpha in 0..=255 {
        for under in 0..=255 {
            for (place, source) in SOURCES.into_iter().enumerate() {
                // Each channel has a source of its own, so none leaks into
                // the next one.
                let next = |by: usize| SOURCES[(place + by) % SOURCES.len()];
                let src = [source, next(3), next(5), alpha];
                let below = [under, 255 - under, under ^ 0x55, under];
                let mut pixel = below;
                pixel.blend_bytes(src);
                let expected = [
                    mixed(src[0], below[0], alpha),
                    mixed(src[1], below[1], alpha),
                    mixed(src[2], below[2], alpha),
                    mixed(255, below[3], alpha),
                ];
                // An opaque color replaces the pixel and a clear one leaves it.
                assert_eq!(pixel, expected, "{src:?} over {below:?}");
            }
        }
    }
}

#[test]
fn a_pixel_of_16_bits_keeps_the_high_bits_of_the_blend_of_its_bytes() {
    fn check<P: Rgb565 + GlyphPixel + PartialEq + std::fmt::Debug>(pixel: P, src: [u8; 4]) {
        let mut bytes = pixel.to_rgba();
        bytes.blend_bytes(src);
        let mut blended = pixel;
        blended.blend_bytes(src);
        assert_eq!(blended, P::from_rgb(bytes), "{src:?} over {pixel:?}");
    }
    for value in 0..=u16::MAX {
        let place = usize::from(value) % SOURCES.len();
        let next = |by: usize| SOURCES[(place + by) % SOURCES.len()];
        for alpha in [0, 1, 37, 128, 200, 254, 255] {
            let src = [next(0), next(3), next(5), alpha];
            check(Rgb565Le(value), src);
            check(Rgb565Be(value), src);
        }
    }
}
