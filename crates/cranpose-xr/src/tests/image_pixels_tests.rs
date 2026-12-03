use cranpose::{ExternalTexture, ImageBitmap};

use super::*;
use crate::eye_camera::FirstRow;

#[test]
fn exact_copy_preserves_opaque_zeroes_transparent_and_premultiplies_edges() {
    // 2x2 image: opaque red, transparent blue, 50% white, opaque green
    let pixels = vec![
        255, 0, 0, 255, // (0, 0)
        0, 0, 255, 0, // (1, 0)
        255, 255, 255, 128, // (0, 1)
        0, 255, 0, 255, // (1, 1)
    ];
    let bitmap = ImageBitmap::from_rgba8(2, 2, pixels).expect("bitmap");
    let prepared = prepare_image(
        &bitmap,
        PixelLayout {
            order: ChannelOrder::Rgba,
            first_row: FirstRow::Top,
            max_size: (4096, 4096),
        },
    )
    .expect("prepared");
    assert_eq!(prepared.size, (2, 2));
    assert_eq!(&prepared.pixels[0..4], &[255, 0, 0, 255]);
    assert_eq!(&prepared.pixels[4..8], &[0, 0, 0, 0]);
    // Linear 0.502 encodes to sRGB ~188 (not 128), preventing dark fringes in sRGB swapchains.
    assert!(
        (186..=190).contains(&prepared.pixels[8]),
        "got {:?}",
        &prepared.pixels[8..12]
    );
    assert_eq!(prepared.pixels[11], 128);
    assert_eq!(&prepared.pixels[12..16], &[0, 255, 0, 255]);
}

#[test]
fn bgra_and_bottom_row_first_transform_channels_and_rows() {
    // Top row red, bottom row blue
    let pixels = vec![
        255, 0, 0, 255, // top
        0, 0, 255, 255, // bottom
    ];
    let bitmap = ImageBitmap::from_rgba8(1, 2, pixels).expect("bitmap");
    let prepared = prepare_image(
        &bitmap,
        PixelLayout {
            order: ChannelOrder::Bgra,
            first_row: FirstRow::Bottom,
            max_size: (0, 0),
        },
    )
    .expect("prepared");
    assert_eq!(prepared.size, (1, 2));
    // Row 0 is now bottom (blue -> BGRA [255, 0, 0, 255]); row 1 is top (red -> BGRA [0, 0, 255, 255])
    assert_eq!(&prepared.pixels[0..4], &[255, 0, 0, 255]);
    assert_eq!(&prepared.pixels[4..8], &[0, 0, 255, 255]);
}

#[test]
fn oversized_bitmap_downscales_with_aspect_ratio_and_area_average() {
    // 4x2 checkerboard of black and white pixels -> 2x1 downscale averages to linear 0.5 (~188 sRGB).
    let mut pixels = Vec::with_capacity(4 * 2 * 4);
    for y in 0..2 {
        for x in 0..4 {
            let v = if (x + y) % 2 == 0 { 255 } else { 0 };
            pixels.extend_from_slice(&[v, v, v, 255]);
        }
    }
    let bitmap = ImageBitmap::from_rgba8(4, 2, pixels).expect("bitmap");
    let prepared = prepare_image(
        &bitmap,
        PixelLayout {
            order: ChannelOrder::Rgba,
            first_row: FirstRow::Top,
            max_size: (2, 2),
        },
    )
    .expect("prepared");
    assert_eq!(prepared.size, (2, 1));
    for chunk in prepared.pixels.as_chunks::<4>().0 {
        assert!((185..=190).contains(&chunk[0]), "got {chunk:?}");
        assert_eq!(chunk[3], 255);
    }
}

#[test]
fn external_handle_bitmap_returns_none() {
    let external = ExternalTexture::new(16, 16, true, 0u32).expect("external");
    let bitmap = external.frame(1);
    assert!(
        prepare_image(
            &bitmap,
            PixelLayout {
                order: ChannelOrder::Rgba,
                first_row: FirstRow::Top,
                max_size: (4096, 4096),
            },
        )
        .is_none()
    );
}
