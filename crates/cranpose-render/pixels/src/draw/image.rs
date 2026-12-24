//! Drawing images: placed where their snap and transform put them, sampled
//! nearest or linear, with their source rect, colour filter and alpha.

use cranpose_render_common::graph_scene::RenderDiagnostics;
use cranpose_ui_graphics::{BlendMode, Point, Rect, whole};

use super::{ClipBounds, Target, UNIT, clip_rect_to_bounds, snap_delta_for_anchor};
use crate::{
    pixel::Pixel,
    scene::{ImageDraw, ImagePlace},
};

/// The device pixels an image covers: its rect where it lands, or the box
/// of its turned rect.
pub(super) fn image_rect(draw: &ImageDraw) -> Rect {
    match &draw.place {
        ImagePlace::Turned(transform) => transform.bounds_for_rect(draw.rect),
        ImagePlace::OnMesh(place, _) => place.reach(),
        ImagePlace::Flat => {
            let snap_delta = draw.snap_anchor.map_or_default(snap_delta_for_anchor);
            draw.rect.translate(snap_delta.x, snap_delta.y)
        }
    }
}

#[inline(never)]
pub(super) fn draw_image<P: Pixel>(
    target: &mut Target<'_, P>,
    draw: &ImageDraw,
    diagnostics: &RenderDiagnostics,
) {
    if let ImagePlace::OnMesh(place, picture) = &draw.place {
        super::mesh::draw_on_mesh(target, draw, (place, picture), diagnostics);
        return;
    }
    let rect = image_rect(draw);
    if draw.alpha <= 0.0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let Some(clip_bounds) = clip_rect_to_bounds(rect, draw.clip, target) else {
        return;
    };
    let Some(sampler) = ImageSampler::of(draw) else {
        return;
    };
    if try_draw_aligned_rgba8(target, rect, clip_bounds, draw, sampler.source, diagnostics) {
        return;
    }
    // A turned image is read back through its transform: each pixel's
    // centre lands somewhere in its rect, or outside it.
    let to_image = match &draw.place {
        ImagePlace::Turned(transform) => match transform.inverse() {
            Some(inverse) => Some(inverse),
            None => return,
        },
        _ => None,
    };
    let image = draw.rect;
    let local = |x: f32, y: f32| match to_image {
        Some(inverse) => {
            let point = inverse.map_point_in_front(Point::new(x, y))?;
            image.contains(point.x, point.y).then(|| {
                (
                    (point.x - image.x) / image.width,
                    (point.y - image.y) / image.height,
                )
            })
        }
        None => Some((
            ((x - rect.x) / rect.width).clamp(0.0, 1.0),
            ((y - rect.y) / rect.height).clamp(0.0, 1.0),
        )),
    };
    for py in clip_bounds.min_y..clip_bounds.max_y {
        let sample_y = py as f32 + 0.5;
        let row = target.row(py, clip_bounds.min_x, clip_bounds.max_x);
        for (px, dst) in (clip_bounds.min_x..).zip(row) {
            let Some((u, v)) = local(px as f32 + 0.5, sample_y) else {
                continue;
            };
            let sample = sampler.sample(u, v);
            if sample[3] > 0.0 {
                dst.blend_paint(&P::paint(sample, draw.blend_mode, diagnostics), 1.0);
            }
        }
    }
}

struct AlignedRgbaSpan {
    src_col: usize,
    src_row0: usize,
    run_len: usize,
}

fn exact_i32(value: f32) -> Option<i32> {
    let bits = value.to_bits();
    let mag = bits & 0x7FFF_FFFF;
    if mag == 0 {
        return Some(0);
    }
    let exp = i32::try_from(mag >> 23).ok()? - 127;
    if !(0..=23).contains(&exp) {
        return None;
    }
    let mantissa = 0x0080_0000 | (mag & 0x007F_FFFF);
    let shift = u32::try_from(23 - exp).ok()?;
    let frac_mask = (1u32 << shift) - 1;
    if (mantissa & frac_mask) != 0 {
        return None;
    }
    let int_mag = i32::try_from(mantissa >> shift).ok()?;
    Some(if (bits & 0x8000_0000) != 0 {
        -int_mag
    } else {
        int_mag
    })
}

fn exact_rect(rect: Rect) -> Option<[i32; 4]> {
    Some([
        exact_i32(rect.x)?,
        exact_i32(rect.y)?,
        exact_i32(rect.width)?,
        exact_i32(rect.height)?,
    ])
}

fn is_aligned_rgba_eligible(draw: &ImageDraw) -> bool {
    matches!(draw.place, ImagePlace::Flat)
        && draw.color_filter.is_none()
        && draw.alpha >= 1.0
        && draw.blend_mode == BlendMode::SrcOver
        && draw.image.format() == cranpose_ui_graphics::ImagePixelFormat::Rgba8
}

fn source_within_image(src: [i32; 4], width: u32, height: u32) -> bool {
    let Ok(img_w) = i32::try_from(width) else {
        return false;
    };
    let Ok(img_h) = i32::try_from(height) else {
        return false;
    };
    src[0] >= 0
        && src[1] >= 0
        && src[0].checked_add(src[2]).is_some_and(|end| end <= img_w)
        && src[1].checked_add(src[3]).is_some_and(|end| end <= img_h)
}

fn clip_axis(
    min: i32,
    max: i32,
    origin: i32,
    src_origin: i32,
    extent: i32,
) -> Option<(usize, usize)> {
    let start = min.checked_sub(origin)?;
    let end = max.checked_sub(origin)?;
    if start < 0 || end < start || end > extent {
        return None;
    }
    Some((
        usize::try_from(src_origin.checked_add(start)?).ok()?,
        usize::try_from(end.checked_sub(start)?).ok()?,
    ))
}

fn aligned_rgba_span(
    rect: Rect,
    clip_bounds: ClipBounds,
    draw: &ImageDraw,
    source: Rect,
) -> Option<AlignedRgbaSpan> {
    if !is_aligned_rgba_eligible(draw) {
        return None;
    }
    let [rect_x, rect_y, rect_w, rect_h] = exact_rect(rect)?;
    let src = exact_rect(source)?;
    if rect_w != src[2]
        || rect_h != src[3]
        || !source_within_image(src, draw.image.width(), draw.image.height())
    {
        return None;
    }
    let (src_col, run_len) =
        clip_axis(clip_bounds.min_x, clip_bounds.max_x, rect_x, src[0], src[2])?;
    let (src_row0, _) = clip_axis(clip_bounds.min_y, clip_bounds.max_y, rect_y, src[1], src[3])?;
    Some(AlignedRgbaSpan {
        src_col,
        src_row0,
        run_len,
    })
}

fn blend_rgba_row<P: Pixel>(
    dst_row: &mut [P],
    src_row: &[[u8; 4]],
    diagnostics: &RenderDiagnostics,
) {
    for (dst, &rgba) in dst_row.iter_mut().zip(src_row) {
        match rgba[3] {
            0 => {}
            255 => *dst = P::opaque(rgba),
            _ => {
                let sample = rgba.map(|channel| UNIT[usize::from(channel)]);
                dst.blend_paint(&P::paint(sample, BlendMode::SrcOver, diagnostics), 1.0);
            }
        }
    }
}

// Exact 1:1 axis-aligned copy/blend for unfiltered full-alpha `SrcOver` RGBA8
// images. When both `rect` and `source` lie on integer coordinates with equal
// dimensions, both nearest and linear sampling land on exact source texel
// centres, so copying opaque rows directly is bit-identical to sampling.
fn try_draw_aligned_rgba8<P: Pixel>(
    target: &mut Target<'_, P>,
    rect: Rect,
    clip_bounds: ClipBounds,
    draw: &ImageDraw,
    source: Rect,
    diagnostics: &RenderDiagnostics,
) -> bool {
    let Some(span) = aligned_rgba_span(rect, clip_bounds, draw, source) else {
        return false;
    };
    if span.run_len == 0 {
        return true;
    }
    let src_pixels = draw.image.pixels().as_chunks::<4>().0;
    let stride = draw.image.width() as usize;
    let opaque = draw.image.is_opaque();
    for (row_offset, py) in (clip_bounds.min_y..clip_bounds.max_y).enumerate() {
        let offset = (span.src_row0 + row_offset) * stride + span.src_col;
        let Some(src_row) = src_pixels.get(offset..offset + span.run_len) else {
            return false;
        };
        let dst_row = target.row(py, clip_bounds.min_x, clip_bounds.max_x);
        if opaque {
            P::copy_opaque_rgba_row(dst_row, src_row);
        } else {
            blend_rgba_row(dst_row, src_row, diagnostics);
        }
    }
    true
}

/// Reads an image's pixels at a place within its rect, with its sampling,
/// source rect, colour filter and alpha applied.
struct ImageSampler<'a> {
    draw: &'a ImageDraw,
    source: Rect,
}

impl<'a> ImageSampler<'a> {
    /// `None` for an image with no pixels of its own to read.
    fn of(draw: &'a ImageDraw) -> Option<Self> {
        let (width, height) = (draw.image.width(), draw.image.height());
        if width == 0
            || height == 0
            || draw.image.format() == cranpose_ui_graphics::ImagePixelFormat::External
        {
            return None;
        }
        let source = draw.src_rect.unwrap_or(Rect {
            x: 0.0,
            y: 0.0,
            width: width as f32,
            height: height as f32,
        });
        Some(Self { draw, source })
    }

    /// The colour at `u`, `v`, the fractions of the rect's width and height.
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let Self { draw, source } = self;
        let image = &draw.image;
        let x = source.x + u * source.width;
        let y = source.y + v * source.height;
        let mut sample = match draw.sampling {
            cranpose_ui_graphics::ImageSampling::Nearest => {
                let src_x = (whole::floor(x) as i32).clamp(0, image.width() as i32 - 1);
                let src_y = (whole::floor(y) as i32).clamp(0, image.height() as i32 - 1);
                sample_image_nearest(image, src_x as u32, src_y as u32)
            }
            cranpose_ui_graphics::ImageSampling::Linear => {
                sample_image_linear(image, x - 0.5, y - 0.5)
            }
        };
        if let Some(filter) = &draw.color_filter {
            sample = filter.apply_rgba(sample);
        }
        sample[3] *= draw.alpha.clamp(0.0, 1.0);
        sample
    }
}

fn sample_image_nearest(
    image: &cranpose_ui_graphics::ImageBitmap,
    src_x: u32,
    src_y: u32,
) -> [f32; 4] {
    image
        .rgba8_pixel(src_y as usize * image.width() as usize + src_x as usize)
        .map(|channel| UNIT[usize::from(channel)])
}

fn sample_image_linear(image: &cranpose_ui_graphics::ImageBitmap, x: f32, y: f32) -> [f32; 4] {
    let img_width = image.width();
    let img_height = image.height();
    let x = x.clamp(0.0, img_width.saturating_sub(1) as f32);
    let y = y.clamp(0.0, img_height.saturating_sub(1) as f32);
    let x0 = whole::floor(x);
    let y0 = whole::floor(y);
    let tx = x - x0;
    let ty = y - y0;
    let x0 = (x0 as i32).clamp(0, img_width as i32 - 1) as u32;
    let y0 = (y0 as i32).clamp(0, img_height as i32 - 1) as u32;
    let x1 = (x0 + 1).min(img_width - 1);
    let y1 = (y0 + 1).min(img_height - 1);
    let top_left = sample_image_nearest(image, x0, y0);
    let top_right = sample_image_nearest(image, x1, y0);
    let bottom_left = sample_image_nearest(image, x0, y1);
    let bottom_right = sample_image_nearest(image, x1, y1);

    let mut out = [0.0; 4];
    for channel in 0..4 {
        let top = top_left[channel] + (top_right[channel] - top_left[channel]) * tx;
        let bottom = bottom_left[channel] + (bottom_right[channel] - bottom_left[channel]) * tx;
        out[channel] = top + (bottom - top) * ty;
    }
    out
}

/// Draws `image`, the size of `rect`, at a rect between whole pixels: each
/// pixel samples the image linearly.
pub(super) fn blit_image_between_pixels<P: Pixel>(
    target: &mut Target<'_, P>,
    rect: Rect,
    clip_bounds: ClipBounds,
    image: &cranpose_ui_graphics::ImageBitmap,
    diagnostics: &RenderDiagnostics,
) {
    for py in clip_bounds.min_y..clip_bounds.max_y {
        let image_y = py as f32 - rect.y;
        let row = target.row(py, clip_bounds.min_x, clip_bounds.max_x);
        for (px, dst) in (clip_bounds.min_x..).zip(row) {
            let src = sample_image_linear(image, px as f32 - rect.x, image_y);
            if src[3] <= 0.0 {
                continue;
            }
            dst.blend_paint(&P::paint(src, BlendMode::SrcOver, diagnostics), 1.0);
        }
    }
}
