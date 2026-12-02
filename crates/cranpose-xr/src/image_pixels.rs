//! Pixel preparation for static image layers: sRGB linear premultiplication, row order, channel
//! order and area-averaged downscaling when a bitmap exceeds the runtime's swapchain limit.

use cranpose::{ImageBitmap, ImagePixelFormat};

use crate::eye_camera::FirstRow;

// Channel order of the swapchain texture that receives the prepared bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelOrder {
    Rgba,
    Bgra,
}

// Target layout for preparing a bitmap's pixels before uploading to a static swapchain or texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelLayout {
    pub(crate) order: ChannelOrder,
    pub(crate) first_row: FirstRow,
    // Maximum `(width, height)` the graphics API accepts; `0` on either axis means unbounded.
    pub(crate) max_size: (u32, u32),
}

// Tightly packed premultiplied sRGB pixel bytes ready for GPU upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedImage {
    pub(crate) size: (u32, u32),
    pub(crate) pixels: Vec<u8>,
}

// Prepares `image` for GPU upload under `layout`. Returns `None` for external-handle bitmaps
// that hold no CPU pixels or empty dimensions.
pub(crate) fn prepare_image(image: &ImageBitmap, layout: PixelLayout) -> Option<PreparedImage> {
    if image.format() == ImagePixelFormat::External {
        return None;
    }
    let src_w = image.width();
    let src_h = image.height();
    if src_w == 0 || src_h == 0 {
        return None;
    }
    let rgba = image.rgba8_pixels();
    let expected = (src_w as usize)
        .checked_mul(src_h as usize)?
        .checked_mul(4)?;
    if rgba.len() < expected {
        return None;
    }
    let (dst_w, dst_h) = fit_size((src_w, src_h), layout.max_size);
    let pixels = if (dst_w, dst_h) == (src_w, src_h) {
        copy_exact(&rgba, (src_w, src_h), layout)
    } else {
        downscale_area(&rgba, (src_w, src_h), (dst_w, dst_h), layout)
    };
    Some(PreparedImage {
        size: (dst_w, dst_h),
        pixels,
    })
}

// Aspect-preserving size that fits inside `max_size`, where `0` on an axis leaves it unbounded.
pub(crate) fn fit_size(size: (u32, u32), max_size: (u32, u32)) -> (u32, u32) {
    let (src_w, src_h) = (size.0.max(1), size.1.max(1));
    let cap_w = if max_size.0 == 0 { src_w } else { max_size.0 };
    let cap_h = if max_size.1 == 0 { src_h } else { max_size.1 };
    if src_w <= cap_w && src_h <= cap_h {
        return (src_w, src_h);
    }
    let scale = (f64::from(cap_w) / f64::from(src_w)).min(f64::from(cap_h) / f64::from(src_h));
    let dst_w = rounded_dim(f64::from(src_w) * scale, cap_w);
    let dst_h = rounded_dim(f64::from(src_h) * scale, cap_h);
    (dst_w, dst_h)
}

fn copy_exact(rgba: &[u8], (width, height): (u32, u32), layout: PixelLayout) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let dst_y = match layout.first_row {
            FirstRow::Top => y,
            FirstRow::Bottom => h - 1 - y,
        };
        let src_row = &rgba[y * w * 4..(y + 1) * w * 4];
        let dst_row = &mut out[dst_y * w * 4..(dst_y + 1) * w * 4];
        for (src, dst) in src_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
        {
            let [r, g, b, a] = *src;
            let premul = match a {
                255 => [r, g, b, 255],
                0 => [0, 0, 0, 0],
                alpha => {
                    let factor = f32::from(alpha) / 255.0;
                    [
                        linear_to_srgb(srgb_to_linear(r) * factor),
                        linear_to_srgb(srgb_to_linear(g) * factor),
                        linear_to_srgb(srgb_to_linear(b) * factor),
                        alpha,
                    ]
                }
            };
            *dst = order_channels(premul, layout.order);
        }
    }
    out
}

fn downscale_area(
    rgba: &[u8],
    (src_w, src_h): (u32, u32),
    (dst_w, dst_h): (u32, u32),
    layout: PixelLayout,
) -> Vec<u8> {
    let sw = src_w as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let mut out = vec![0u8; dw * dh * 4];
    let scale_x = src_w as f32 / dst_w as f32;
    let scale_y = src_h as f32 / dst_h as f32;
    let max_x = src_w as usize - 1;
    let max_y = src_h as usize - 1;

    for dy in 0..dh {
        let sy0 = dy as f32 * scale_y;
        let sy1 = (dy + 1) as f32 * scale_y;
        let iy0 = floor_index(sy0, max_y);
        let iy1 = ceil_last_index(sy1, max_y);
        let dst_y = match layout.first_row {
            FirstRow::Top => dy,
            FirstRow::Bottom => dh - 1 - dy,
        };
        let dst_row = &mut out[dst_y * dw * 4..(dst_y + 1) * dw * 4];
        for dx in 0..dw {
            let sx0 = dx as f32 * scale_x;
            let sx1 = (dx + 1) as f32 * scale_x;
            let ix0 = floor_index(sx0, max_x);
            let ix1 = ceil_last_index(sx1, max_x);
            let (mut sum_r, mut sum_g, mut sum_b, mut sum_a, mut sum_w) =
                (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
            for iy in iy0..=iy1 {
                let wy = ((iy + 1) as f32).min(sy1) - (iy as f32).max(sy0);
                let row_base = iy * sw;
                for ix in ix0..=ix1 {
                    let wx = ((ix + 1) as f32).min(sx1) - (ix as f32).max(sx0);
                    let w = wx * wy;
                    if w <= 0.0 {
                        continue;
                    }
                    let idx = (row_base + ix) * 4;
                    let a = f32::from(rgba[idx + 3]) / 255.0;
                    sum_w += w;
                    if a > 0.0 {
                        let wa = w * a;
                        sum_r += srgb_to_linear(rgba[idx]) * wa;
                        sum_g += srgb_to_linear(rgba[idx + 1]) * wa;
                        sum_b += srgb_to_linear(rgba[idx + 2]) * wa;
                        sum_a += wa;
                    }
                }
            }
            let inv_w = if sum_w > 0.0 { 1.0 / sum_w } else { 0.0 };
            let premul = [
                linear_to_srgb(sum_r * inv_w),
                linear_to_srgb(sum_g * inv_w),
                linear_to_srgb(sum_b * inv_w),
                unit_to_byte(sum_a * inv_w),
            ];
            let dst = dx * 4;
            dst_row[dst..dst + 4].copy_from_slice(&order_channels(premul, layout.order));
        }
    }
    out
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 1..=limit before casting to u32"
)]
fn rounded_dim(value: f64, limit: u32) -> u32 {
    (value.round().clamp(1.0, f64::from(limit))) as u32
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=limit before casting to usize"
)]
fn floor_index(value: f32, limit: usize) -> usize {
    (value.floor().clamp(0.0, limit as f32)) as usize
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=limit before casting to usize"
)]
fn ceil_last_index(value: f32, limit: usize) -> usize {
    ((value.ceil() - 1.0).clamp(0.0, limit as f32)) as usize
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=255 before casting to u8"
)]
fn unit_to_byte(unit: f32) -> u8 {
    (unit.clamp(0.0, 1.0) * 255.0).round() as u8
}

const fn order_channels(rgba: [u8; 4], order: ChannelOrder) -> [u8; 4] {
    match order {
        ChannelOrder::Rgba => rgba,
        ChannelOrder::Bgra => [rgba[2], rgba[1], rgba[0], rgba[3]],
    }
}

fn srgb_to_linear(byte: u8) -> f32 {
    let s = f32::from(byte) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(linear: f32) -> u8 {
    let clamped = linear.clamp(0.0, 1.0);
    let encoded = if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    unit_to_byte(encoded)
}

#[cfg(test)]
#[path = "tests/image_pixels_tests.rs"]
mod tests;
