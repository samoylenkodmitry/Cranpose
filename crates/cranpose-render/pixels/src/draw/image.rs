//! Drawing images: placed where their snap and transform put them, sampled
//! nearest or linear, with their source rect, colour filter and alpha.

use std::array::from_fn;

use cranpose_render_common::graph_scene::RenderDiagnostics;
use cranpose_ui_graphics::{
    BlendMode, ColorFilter, ImageBitmap, ImagePixelFormat, ImageSampling, Point, Rect, whole,
};

use super::{ClipBounds, Target, UNIT, clip_rect_to_bounds, opaque_bytes, snap_delta_for_anchor};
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
    let Some(clip_bounds) = clip_rect_to_bounds(rect, draw.clip.rect(), target) else {
        return;
    };
    let Some(sampler) = ImageSampler::of(draw) else {
        return;
    };
    if try_draw_aligned_rgba8(target, rect, clip_bounds, draw, sampler.source, diagnostics) {
        return;
    }
    let ImagePlace::Turned(transform) = &draw.place else {
        let part =
            |pixel: i32, start: f32, len: f32| ((pixel as f32 + 0.5 - start) / len).clamp(0.0, 1.0);
        draw_straight(
            target,
            clip_bounds,
            &sampler.ink,
            |px| sampler.column(part(px, rect.x, rect.width)),
            |py| sampler.row(part(py, rect.y, rect.height)),
            diagnostics,
        );
        return;
    };
    // A turned image is read back through its transform: each pixel's
    // centre lands somewhere in its rect, or outside it.
    let Some(inverse) = transform.inverse() else {
        return;
    };
    let image = draw.rect;
    for py in clip_bounds.min_y..clip_bounds.max_y {
        let sample_y = py as f32 + 0.5;
        let row = target.row(py, clip_bounds.min_x, clip_bounds.max_x);
        for (px, dst) in (clip_bounds.min_x..).zip(row) {
            let Some(point) = inverse.map_point_in_front(Point::new(px as f32 + 0.5, sample_y))
            else {
                continue;
            };
            if !image.contains(point.x, point.y) {
                continue;
            }
            let sample = sampler.sample(
                (point.x - image.x) / image.width,
                (point.y - image.y) / image.height,
            );
            if sample[3] > 0.0 {
                dst.blend_paint(&P::paint(sample, draw.blend_mode, diagnostics), 1.0);
            }
        }
    }
}

// The two texels a device pixel reads along one axis, and the share of the
// second one. A nearest sample reads one texel twice.
#[derive(Clone, Copy, Default)]
struct Reach {
    first: u32,
    second: u32,
    share: f32,
}

impl Reach {
    fn sampled(at: f32, len: u32, sampling: ImageSampling) -> Self {
        match sampling {
            ImageSampling::Nearest => {
                let texel = texel_at(whole::floor(at), len);
                Self {
                    first: texel,
                    second: texel,
                    share: 0.0,
                }
            }
            ImageSampling::Linear => Self::linear(at - 0.5, len),
        }
    }

    fn linear(at: f32, len: u32) -> Self {
        let at = at.clamp(0.0, len.saturating_sub(1) as f32);
        let floor = whole::floor(at);
        let first = texel_at(floor, len);
        Self {
            first,
            second: (first + 1).min(len - 1),
            share: at - floor,
        }
    }
}

// The texel at the whole number `at` of `len` texels, the nearest one outside.
fn texel_at(at: f32, len: u32) -> u32 {
    u32::try_from(whole::to_i32(at)).map_or(0, |texel| texel.min(len - 1))
}

fn mix(first: f32, second: f32, share: f32) -> f32 {
    first + (second - first) * share
}

// The pixels of an image and what a draw does with each colour it reads there.
struct ImageInk<'a> {
    image: &'a ImageBitmap,
    color_filter: Option<&'a ColorFilter>,
    alpha: f32,
    blend_mode: BlendMode,
}

impl ImageInk<'_> {
    // Every pixel it covers takes the bytes of the image alone.
    fn is_opaque(&self) -> bool {
        self.image.is_opaque()
            && self.alpha >= 1.0
            && self.color_filter.is_none()
            && self.blend_mode == BlendMode::SrcOver
    }

    fn finish(&self, mut sample: [f32; 4]) -> [f32; 4] {
        if let Some(filter) = self.color_filter {
            sample = filter.apply_rgba(sample);
        }
        sample[3] *= self.alpha.clamp(0.0, 1.0);
        sample
    }

    fn read_row(&self, row: u32, columns: &[Reach], out: &mut TileRow) {
        let width = self.image.width() as usize;
        let start = row as usize * width;
        if self.image.format() == ImagePixelFormat::Rgba8 {
            let texels = &self.image.pixels().as_chunks::<4>().0[start..start + width];
            mix_columns(|column| texels[column], columns, out);
        } else {
            mix_columns(
                |column| self.image.rgba8_pixel(start + column),
                columns,
                out,
            );
        }
    }
}

fn mix_columns(texel: impl Fn(usize) -> [u8; 4], columns: &[Reach], out: &mut TileRow) {
    for (column, out) in columns.iter().zip(out) {
        let first = texel(column.first as usize).map(|channel| UNIT[usize::from(channel)]);
        let second = texel(column.second as usize).map(|channel| UNIT[usize::from(channel)]);
        *out = from_fn(|channel| mix(first[channel], second[channel], column.share));
    }
}

const TILE: usize = 64;
type TileRow = [[f32; 4]; TILE];

// A column reads the same texels in every row, and neighbouring rows of an
// enlarged image read the same texel rows, so both are worked out once a tile.
fn draw_straight<P: Pixel>(
    target: &mut Target<'_, P>,
    clip_bounds: ClipBounds,
    ink: &ImageInk<'_>,
    along_x: impl Fn(i32) -> Reach,
    along_y: impl Fn(i32) -> Reach,
    diagnostics: &RenderDiagnostics,
) {
    let opaque = ink.is_opaque();
    let mut columns = [Reach::default(); TILE];
    let mut rows: [(Option<u32>, TileRow); 2] = [(None, [[0.0; 4]; TILE]); 2];
    for min_x in (clip_bounds.min_x..clip_bounds.max_x).step_by(TILE) {
        let max_x = clip_bounds.max_x.min(min_x + TILE as i32);
        let columns = &mut columns[..max_x.abs_diff(min_x) as usize];
        for (px, column) in (min_x..).zip(columns.iter_mut()) {
            *column = along_x(px);
        }
        rows[0].0 = None;
        rows[1].0 = None;
        for py in clip_bounds.min_y..clip_bounds.max_y {
            let reach = along_y(py);
            if rows[0].0 != Some(reach.first) {
                rows.swap(0, 1);
            }
            for (row, texel_row) in rows.iter_mut().zip([reach.first, reach.second]) {
                if row.0 != Some(texel_row) {
                    row.0 = Some(texel_row);
                    ink.read_row(texel_row, columns, &mut row.1);
                }
            }
            let samples = rows[0].1.iter().zip(&rows[1].1).map(|(top, bottom)| {
                from_fn(|channel| mix(top[channel], bottom[channel], reach.share))
            });
            let pixels = target.row(py, min_x, max_x);
            if opaque {
                for (dst, sample) in pixels.iter_mut().zip(samples) {
                    *dst = P::opaque(opaque_bytes(sample));
                }
                continue;
            }
            for (dst, sample) in pixels.iter_mut().zip(samples) {
                let sample = ink.finish(sample);
                if sample[3] > 0.0 {
                    dst.blend_paint(&P::paint(sample, ink.blend_mode, diagnostics), 1.0);
                }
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
        && draw.image.format() == ImagePixelFormat::Rgba8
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
    ink: ImageInk<'a>,
    source: Rect,
    sampling: ImageSampling,
}

impl<'a> ImageSampler<'a> {
    /// `None` for an image with no pixels of its own to read.
    fn of(draw: &'a ImageDraw) -> Option<Self> {
        let (width, height) = (draw.image.width(), draw.image.height());
        if width == 0 || height == 0 || draw.image.format() == ImagePixelFormat::External {
            return None;
        }
        Some(Self {
            ink: ImageInk {
                image: &draw.image,
                color_filter: draw.color_filter.as_ref(),
                alpha: draw.alpha,
                blend_mode: draw.blend_mode,
            },
            source: draw.src_rect.unwrap_or(Rect {
                x: 0.0,
                y: 0.0,
                width: width as f32,
                height: height as f32,
            }),
            sampling: draw.sampling,
        })
    }

    // The texels at `u`, a fraction of the rect's width.
    fn column(&self, u: f32) -> Reach {
        let at = self.source.x + u * self.source.width;
        Reach::sampled(at, self.ink.image.width(), self.sampling)
    }

    // The texels at `v`, a fraction of the rect's height.
    fn row(&self, v: f32) -> Reach {
        let at = self.source.y + v * self.source.height;
        Reach::sampled(at, self.ink.image.height(), self.sampling)
    }

    /// The colour at `u`, `v`, the fractions of the rect's width and height.
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let (column, row) = (self.column(u), self.row(v));
        let image = self.ink.image;
        let texel = |x: u32, y: u32| {
            image
                .rgba8_pixel(y as usize * image.width() as usize + x as usize)
                .map(|channel| UNIT[usize::from(channel)])
        };
        let across = |y: u32| -> [f32; 4] {
            let (first, second) = (texel(column.first, y), texel(column.second, y));
            from_fn(|channel| mix(first[channel], second[channel], column.share))
        };
        let (top, bottom) = (across(row.first), across(row.second));
        self.ink.finish(from_fn(|channel| {
            mix(top[channel], bottom[channel], row.share)
        }))
    }
}

/// Draws `image`, the size of `rect`, at a rect between whole pixels: each
/// pixel samples the image linearly.
pub(super) fn blit_image_between_pixels<P: Pixel>(
    target: &mut Target<'_, P>,
    rect: Rect,
    clip_bounds: ClipBounds,
    image: &ImageBitmap,
    diagnostics: &RenderDiagnostics,
) {
    draw_straight(
        target,
        clip_bounds,
        &ImageInk {
            image,
            color_filter: None,
            alpha: 1.0,
            blend_mode: BlendMode::SrcOver,
        },
        |px| Reach::linear(px as f32 - rect.x, image.width()),
        |py| Reach::linear(py as f32 - rect.y, image.height()),
        diagnostics,
    );
}
