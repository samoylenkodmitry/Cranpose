// Separable sliding-window integer box blur over straight/premultiplied RGBA8
// target buffers. Three passes approximate a Gaussian cleanly in O(1) time per
// pixel independent of blur radius, with zero unsafe code and lazy allocation
// only when a scene actually draws a backdrop blur.

use cranpose_ui_graphics::{float::is_finite_positive, whole};

use super::{ClipBounds, Target, clip_rect_to_window, fill_rows::FillRows};
use crate::{
    backdrop::{BackdropDraw, BackdropWork},
    pixel::Pixel,
};

// Bounds scratch memory and frame time for extreme caller-supplied radii.
pub(crate) const MAX_BLUR_RADIUS: u32 = 64;

// Splits a positive blur radius across up to three box passes so the total
// combined support equals the clamped radius.
pub(crate) fn blur_box_radii(radius: f32) -> [u32; 3] {
    if !is_finite_positive(radius) {
        return [0; 3];
    }
    let clamped = whole::round(radius).clamp(1.0, MAX_BLUR_RADIUS as f32);
    let total = u32::try_from(whole::to_i32(clamped)).unwrap_or(MAX_BLUR_RADIUS);
    let base = total / 3;
    let rem = total % 3;
    [base + u32::from(rem > 0), base + u32::from(rem > 1), base]
}

// Total kernel half-support in pixels along one axis.
pub(crate) fn blur_support(radius: f32) -> i32 {
    let passes = blur_box_radii(radius);
    (passes[0] + passes[1] + passes[2]) as i32
}

// The clipped write bounds and expanded source read bounds for `draw` within
// `window`; `None` when it blurs nothing there. Both `blur_backdrop` and
// damage expansion share this geometry so partial-damage redraws always cover
// every pixel the blur reads.
pub(crate) fn blur_sample_bounds(
    draw: &BackdropDraw,
    window: ClipBounds,
) -> Option<(ClipBounds, ClipBounds)> {
    let BackdropWork::Blur { radius_x, radius_y } = draw.work else {
        return None;
    };
    let write = clip_rect_to_window(draw.rect, draw.clip, window)?;
    let pad_x = blur_support(radius_x);
    let pad_y = blur_support(radius_y);
    if pad_x == 0 && pad_y == 0 {
        return None;
    }
    let src = ClipBounds {
        min_x: write.min_x.saturating_sub(pad_x).max(window.min_x),
        min_y: write.min_y.saturating_sub(pad_y).max(window.min_y),
        max_x: write.max_x.saturating_add(pad_x).min(window.max_x),
        max_y: write.max_y.saturating_add(pad_y).min(window.max_y),
    };
    Some((write, src))
}

fn span(end: i32, start: i32) -> usize {
    usize::try_from(end.saturating_sub(start)).unwrap_or(0)
}

#[cold]
#[inline(never)]
pub(crate) fn blur_backdrop(target: &mut Target<'_, [u8; 4]>, draw: &BackdropDraw) {
    let BackdropWork::Blur { radius_x, radius_y } = draw.work else {
        return;
    };
    let Some((write, src)) = blur_sample_bounds(draw, target.window()) else {
        return;
    };
    let rx_passes = blur_box_radii(radius_x);
    let ry_passes = blur_box_radii(radius_y);
    let w = span(src.max_x, src.min_x);
    let h = span(src.max_y, src.min_y);
    let run_h = w > 1 && rx_passes.iter().any(|&r| r > 0);
    let run_v = h > 1 && ry_passes.iter().any(|&r| r > 0);
    if !run_h && !run_v {
        return;
    }

    let Some(len) = w.checked_mul(h) else {
        return;
    };
    let mut buf_a = Vec::with_capacity(len);
    for py in src.min_y..src.max_y {
        buf_a.extend_from_slice(target.row(py, src.min_x, src.max_x));
    }
    let mut buf_b = vec![[0u8; 4]; len];

    if run_h {
        for radius in rx_passes {
            if radius > 0 {
                box_blur_h(&buf_a, &mut buf_b, w, h, radius);
                std::mem::swap(&mut buf_a, &mut buf_b);
            }
        }
    }
    if run_v {
        let mut acc = vec![[0u32; 4]; w];
        for radius in ry_passes {
            if radius > 0 {
                box_blur_v(&buf_a, &mut buf_b, w, h, radius, &mut acc);
                std::mem::swap(&mut buf_a, &mut buf_b);
            }
        }
    }

    let fill = FillRows::of_rounded(draw.rect, &draw.radii.unwrap_or_default(), write);
    let bounds = fill.bounds;
    for py in bounds.min_y..bounds.max_y {
        let row = target.row(py, bounds.min_x, bounds.max_x);
        let first = span(py, src.min_y) * w + span(bounds.min_x, src.min_x);
        let blurred = &buf_a[first..first + row.len()];
        let Some(cut) = fill.cut_row(py) else {
            row.copy_from_slice(blurred);
            continue;
        };
        cut.paint_cuts(row, |x, pixel, share| {
            *pixel = blurred[span(x, bounds.min_x)].mix(*pixel, share);
        });
        if cut.start < cut.end {
            let whole = span(cut.start, bounds.min_x)..span(cut.end, bounds.min_x);
            row[whole.clone()].copy_from_slice(&blurred[whole]);
        }
    }
}

fn avg_pixel(sum: [u32; 4], half: u32, win: u32) -> [u8; 4] {
    sum.map(|channel| ((channel + half) / win).to_le_bytes()[0])
}

fn add_pixel(sum: &mut [u32; 4], pixel: [u8; 4]) {
    sum[0] += u32::from(pixel[0]);
    sum[1] += u32::from(pixel[1]);
    sum[2] += u32::from(pixel[2]);
    sum[3] += u32::from(pixel[3]);
}

fn sub_pixel(sum: &mut [u32; 4], pixel: [u8; 4]) {
    sum[0] -= u32::from(pixel[0]);
    sum[1] -= u32::from(pixel[1]);
    sum[2] -= u32::from(pixel[2]);
    sum[3] -= u32::from(pixel[3]);
}

#[cold]
#[inline(never)]
fn box_blur_h(src: &[[u8; 4]], dst: &mut [[u8; 4]], w: usize, h: usize, radius: u32) {
    let r = radius as usize;
    let half = radius;
    let win = 2 * radius + 1;
    let last = w - 1;
    for y in 0..h {
        let start = y * w;
        let s = &src[start..start + w];
        let d = &mut dst[start..start + w];
        let first = s[0];
        let mut sum = [
            u32::from(first[0]) * (radius + 1),
            u32::from(first[1]) * (radius + 1),
            u32::from(first[2]) * (radius + 1),
            u32::from(first[3]) * (radius + 1),
        ];
        for k in 1..=r {
            add_pixel(&mut sum, s[k.min(last)]);
        }
        d[0] = avg_pixel(sum, half, win);
        for x in 1..w {
            add_pixel(&mut sum, s[(x + r).min(last)]);
            sub_pixel(&mut sum, s[x.saturating_sub(r + 1)]);
            d[x] = avg_pixel(sum, half, win);
        }
    }
}

#[cold]
#[inline(never)]
fn box_blur_v(
    src: &[[u8; 4]],
    dst: &mut [[u8; 4]],
    w: usize,
    h: usize,
    radius: u32,
    acc: &mut [[u32; 4]],
) {
    let r = radius as usize;
    let half = radius;
    let win = 2 * radius + 1;
    let last = h - 1;
    for (a, &pixel) in acc.iter_mut().zip(&src[..w]) {
        *a = [
            u32::from(pixel[0]) * (radius + 1),
            u32::from(pixel[1]) * (radius + 1),
            u32::from(pixel[2]) * (radius + 1),
            u32::from(pixel[3]) * (radius + 1),
        ];
    }
    for k in 1..=r {
        let row_start = k.min(last) * w;
        for (a, &pixel) in acc.iter_mut().zip(&src[row_start..row_start + w]) {
            add_pixel(a, pixel);
        }
    }
    for (out, &sum) in dst[..w].iter_mut().zip(acc.iter()) {
        *out = avg_pixel(sum, half, win);
    }
    for y in 1..h {
        let add_start = (y + r).min(last) * w;
        let sub_start = y.saturating_sub(r + 1) * w;
        let dst_start = y * w;
        let add_row = &src[add_start..add_start + w];
        let sub_row = &src[sub_start..sub_start + w];
        let dst_row = &mut dst[dst_start..dst_start + w];
        for ((a, (&p_add, &p_sub)), out) in
            acc.iter_mut().zip(add_row.iter().zip(sub_row)).zip(dst_row)
        {
            add_pixel(a, p_add);
            sub_pixel(a, p_sub);
            *out = avg_pixel(*a, half, win);
        }
    }
}

#[cfg(test)]
#[path = "../tests/blur_tests.rs"]
mod tests;
