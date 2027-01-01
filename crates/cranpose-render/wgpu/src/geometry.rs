use cranpose_render_common::graph::quad_bounds;
use cranpose_ui_graphics::{Point, Rect, float::is_finite_positive, whole};

use crate::{offscreen::COMPOSITION_BYTES_PER_PIXEL, scene::SnapAnchor};

const QUAD_AXIS_ALIGNMENT_TOLERANCE: f32 = 1e-4;
pub(crate) const DEVICE_SNAP_SUBPIXEL_STEPS: f32 = 16.0;

pub(crate) fn offscreen_byte_size(width: u32, height: u32) -> u64 {
    (width as u64) * (height as u64) * COMPOSITION_BYTES_PER_PIXEL
}

/// Whole device pixels: an integral origin and a pixel size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DevicePixelBounds {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

pub(crate) fn anchored_device_rect(
    rect: Rect,
    snap_anchor: Option<SnapAnchor>,
    root_scale: f32,
) -> Rect {
    snap_anchor
        .and_then(|anchor| {
            axis_aligned_quad_rect(canonicalized_anchored_scaled_quad(
                [
                    [rect.x, rect.y],
                    [rect.x + rect.width, rect.y],
                    [rect.x, rect.y + rect.height],
                    [rect.x + rect.width, rect.y + rect.height],
                ],
                anchor,
                root_scale,
            ))
        })
        .unwrap_or_else(|| canonicalized_scaled_rect(rect, root_scale))
}

pub(crate) fn translation_stable_anchored_device_pixel_bounds(
    rect: Rect,
    snap_anchor: Option<SnapAnchor>,
    root_scale: f32,
    max_texture_dim: u32,
) -> Option<DevicePixelBounds> {
    if !is_finite_positive(root_scale) {
        return None;
    }

    let device_rect = anchored_device_rect(rect, snap_anchor, root_scale);
    let min_x = device_rect.x.floor();
    let min_y = device_rect.y.floor();
    let width = (device_rect.width.ceil() + 1.0).max(0.0) as u32;
    let height = (device_rect.height.ceil() + 1.0).max(0.0) as u32;
    if width == 0 || height == 0 || width > max_texture_dim || height > max_texture_dim {
        return None;
    }

    Some(DevicePixelBounds {
        x: min_x,
        y: min_y,
        width,
        height,
    })
}

pub(crate) fn translate_quad(mut quad: [[f32; 2]; 4], delta: Point) -> [[f32; 2]; 4] {
    for [x, y] in &mut quad {
        *x += delta.x;
        *y += delta.y;
    }
    quad
}

pub(crate) fn scaled_quad(mut quad: [[f32; 2]; 4], scale: f32) -> [[f32; 2]; 4] {
    for [x, y] in &mut quad {
        *x *= scale;
        *y *= scale;
    }
    quad
}

pub(crate) fn canonicalize_device_coordinate(value: f32) -> f32 {
    // Power-of-two scaling is exact in `f32`, so a `value` whose sixteenths
    // are whole already comes back as it is.
    let steps = DEVICE_SNAP_SUBPIXEL_STEPS;
    let scaled = value * steps;
    if scaled.abs() < whole::WHOLE_FROM {
        whole::round(scaled) / steps
    } else {
        value
    }
}

pub(crate) fn canonicalized_scaled_rect(rect: Rect, scale: f32) -> Rect {
    let left = canonicalize_device_coordinate(rect.x * scale);
    let top = canonicalize_device_coordinate(rect.y * scale);
    let right = canonicalize_device_coordinate((rect.x + rect.width) * scale);
    let bottom = canonicalize_device_coordinate((rect.y + rect.height) * scale);
    Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// `rect` in device pixels at `scale`: snapped to the device grid when
/// `snapped`.
pub(crate) fn device_rect(rect: Rect, scale: f32, snapped: bool) -> Rect {
    if snapped {
        canonicalized_scaled_rect(rect, scale)
    } else {
        Rect {
            x: rect.x * scale,
            y: rect.y * scale,
            width: rect.width * scale,
            height: rect.height * scale,
        }
    }
}

pub(crate) fn canonicalized_scaled_quad(mut quad: [[f32; 2]; 4], scale: f32) -> [[f32; 2]; 4] {
    for [x, y] in &mut quad {
        *x = canonicalize_device_coordinate(*x * scale);
        *y = canonicalize_device_coordinate(*y * scale);
    }
    quad
}

pub(crate) fn canonicalized_anchored_scaled_quad(
    mut quad: [[f32; 2]; 4],
    anchor: SnapAnchor,
    root_scale: f32,
) -> [[f32; 2]; 4] {
    if !is_finite_positive(root_scale) {
        return canonicalized_scaled_quad(quad, root_scale);
    }
    let origin = snapped_anchor_device_origin(anchor, root_scale);
    for [x, y] in &mut quad {
        *x = origin.x + canonicalize_device_coordinate((*x - anchor.origin.x) * root_scale);
        *y = origin.y + canonicalize_device_coordinate((*y - anchor.origin.y) * root_scale);
    }
    quad
}

// How far below the next whole pixel a place snaps up to it: half a pixel,
// and the half step within which the 1/16 pixel grid takes it to that half.
const SNAP_UP_WITHIN: f64 = 0.5 + 0.5 / DEVICE_SNAP_SUBPIXEL_STEPS as f64;

// The device place that the logical `origin` snaps to: the 1/16 pixel grid
// first and a whole pixel then, halves away from zero both times, which is
// one rounding down past `SNAP_UP_WITHIN`.
#[inline]
fn snapped_place(origin: Point, root_scale: f64) -> [f64; 2] {
    let place = [origin.x, origin.y].map(|axis| f64::from(axis) * root_scale);
    // One test for both axes leaves the arithmetic of the two to SIMD.
    if holds_fractions(place[0]) && holds_fractions(place[1]) {
        place.map(snapped_axis)
    } else {
        snapped_far_place(place)
    }
}

#[inline]
fn holds_fractions(axis: f64) -> bool {
    axis.abs() < whole::WHOLE_FROM_F64
}

#[inline]
fn snapped_axis(axis: f64) -> f64 {
    whole::floor_size(axis.abs() + SNAP_UP_WITHIN).copysign(axis)
}

#[cold]
#[inline(never)]
fn snapped_far_place(place: [f64; 2]) -> [f64; 2] {
    place.map(|axis| {
        if holds_fractions(axis) {
            snapped_axis(axis)
        } else {
            axis
        }
    })
}

pub(crate) fn snapped_anchor_device_origin(anchor: SnapAnchor, root_scale: f32) -> Point {
    if !is_finite_positive(root_scale) {
        return Point::default();
    }
    let [x, y] = snapped_place(anchor.origin, f64::from(root_scale)).map(|axis| axis as f32);
    Point::new(x, y)
}

// Precomputed segment scale for repeated snap-delta calculations.
// For exact power-of-two IEEE-754 scales (`1.0`, `2.0`, `4.0`, `0.5`, ...),
// `inv = 1.0 / scale` is exact so `place * inv` matches `place / scale`
// bit-for-bit without a floating-point division per op. Keeping the struct
// 16 bytes lets SysV/AAPCS pass it in two float registers without stack spills.
#[derive(Clone, Copy)]
pub(crate) struct SnapScale {
    scale: f64,
    inv: f64,
}

impl SnapScale {
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn of(root_scale: f32) -> Self {
        if !is_finite_positive(root_scale) {
            return Self {
                scale: 0.0,
                inv: 0.0,
            };
        }
        let scale = f64::from(root_scale);
        let bits = root_scale.to_bits();
        let exponent = (bits >> 23) & 0xff;
        let inv = if (bits & 0x007f_ffff) == 0 && exponent != 0 && exponent < 0xff {
            1.0 / scale
        } else {
            0.0
        };
        Self { scale, inv }
    }

    #[inline]
    pub(crate) fn is_valid(self) -> bool {
        self.scale != 0.0
    }

    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "scale came from a finite positive f32 via f64::from, or 0.0 when invalid"
    )]
    pub(crate) fn raw(self) -> f32 {
        self.scale as f32
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn delta(self, origin: Point) -> Point {
        if self.scale == 0.0 {
            return Point::default();
        }
        let [x, y] = snapped_place(origin, self.scale);
        let (lx, ly) = if self.inv != 0.0 {
            (x * self.inv, y * self.inv)
        } else {
            (x / self.scale, y / self.scale)
        };
        let axis = |snapped: f64, coord: f32| (snapped - f64::from(coord)) as f32;
        Point::new(axis(lx, origin.x), axis(ly, origin.y))
    }
}

#[inline]
pub(crate) fn snap_delta_for_anchor(anchor: SnapAnchor, root_scale: f32) -> Point {
    SnapScale::of(root_scale).delta(anchor.origin)
}

fn quad_is_axis_aligned_rect(quad: [[f32; 2]; 4]) -> bool {
    (quad[0][1] - quad[1][1]).abs() <= QUAD_AXIS_ALIGNMENT_TOLERANCE
        && (quad[2][1] - quad[3][1]).abs() <= QUAD_AXIS_ALIGNMENT_TOLERANCE
        && (quad[0][0] - quad[2][0]).abs() <= QUAD_AXIS_ALIGNMENT_TOLERANCE
        && (quad[1][0] - quad[3][0]).abs() <= QUAD_AXIS_ALIGNMENT_TOLERANCE
}

pub(crate) fn axis_aligned_quad_rect(dest_quad: [[f32; 2]; 4]) -> Option<Rect> {
    if !quad_is_axis_aligned_rect(dest_quad) {
        return None;
    }

    let min_x = dest_quad[0][0].min(dest_quad[2][0]);
    let max_x = dest_quad[1][0].max(dest_quad[3][0]);
    let min_y = dest_quad[0][1].min(dest_quad[1][1]);
    let max_y = dest_quad[2][1].max(dest_quad[3][1]);

    if !min_x.is_finite()
        || !max_x.is_finite()
        || !min_y.is_finite()
        || !max_y.is_finite()
        || max_x <= min_x
        || max_y <= min_y
    {
        return None;
    }

    Some(Rect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    })
}

// Where a segment's device space lands in the device space of the target it
// draws into. Only a layer drawn in place under its rigid transform moves its
// segments. A pass asks for each draw whether its segment stays where it is, so
// that answer is the variant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SegmentTransform {
    Identity,
    Moved(AffineMap),
}

// An invertible affine map, with the inverse the shape stage maps fragments
// back through.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AffineMap {
    linear: [f32; 4],
    translation: [f32; 2],
    inverse: [f32; 4],
}

impl AffineMap {
    const IDENTITY: Self = Self {
        linear: [1.0, 0.0, 0.0, 1.0],
        translation: [0.0, 0.0],
        inverse: [1.0, 0.0, 0.0, 1.0],
    };

    fn map(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [a, b, c, d] = self.linear;
        [
            a * x + b * y + self.translation[0],
            c * x + d * y + self.translation[1],
        ]
    }

    fn unmap(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [a, b, c, d] = self.inverse;
        let (x, y) = (x - self.translation[0], y - self.translation[1]);
        [a * x + b * y, c * x + d * y]
    }
}

impl From<AffineMap> for SegmentTransform {
    fn from(map: AffineMap) -> Self {
        if map == AffineMap::IDENTITY {
            Self::Identity
        } else {
            Self::Moved(map)
        }
    }
}

impl SegmentTransform {
    // The map `p -> linear * p + translation`, `linear` row-major; `None`
    // when `linear` is singular.
    pub(crate) fn affine(linear: [f32; 4], translation: [f32; 2]) -> Option<Self> {
        let [a, b, c, d] = linear;
        let determinant = a * d - b * c;
        if !determinant.is_finite() || determinant.abs() <= f32::EPSILON {
            return None;
        }
        let reciprocal = 1.0 / determinant;
        Some(Self::from(AffineMap {
            linear,
            translation,
            inverse: [
                d * reciprocal,
                -b * reciprocal,
                -c * reciprocal,
                a * reciprocal,
            ],
        }))
    }

    pub(crate) fn is_identity(self) -> bool {
        matches!(self, Self::Identity)
    }

    // Whether the map turns or skews the edges of an upright rect.
    pub(crate) fn slants(self) -> bool {
        matches!(self, Self::Moved(map) if map.linear[1] != 0.0 || map.linear[2] != 0.0)
    }

    pub(crate) fn bits(self) -> [u32; 6] {
        let ([a, b, c, d], [x, y], _) = self.uniform_parts();
        [a, b, c, d, x, y].map(f32::to_bits)
    }

    // `self` applied first, then `outer`.
    pub(crate) fn then(self, outer: Self) -> Self {
        match (self, outer) {
            (Self::Identity, other) | (other, Self::Identity) => other,
            (Self::Moved(inner), Self::Moved(outer)) => Self::from(AffineMap {
                linear: multiply_linear(outer.linear, inner.linear),
                translation: outer.map(inner.translation),
                inverse: multiply_linear(inner.inverse, outer.inverse),
            }),
        }
    }

    // The target-space bounds of a rect of the segment's device space.
    pub(crate) fn target_bounds(self, rect: Rect) -> Rect {
        match self {
            Self::Identity => rect,
            Self::Moved(map) => corner_bounds(rect, |corner| map.map(corner)),
        }
    }

    // The segment-space bounds of a rect of the target's device space.
    pub(crate) fn segment_bounds(self, rect: Rect) -> Rect {
        match self {
            Self::Identity => rect,
            Self::Moved(map) => corner_bounds(rect, |corner| map.unmap(corner)),
        }
    }

    // The linear part (row-major) and translation of the map, and the
    // linear part of its inverse, as the viewport uniform carries them.
    pub(crate) fn uniform_parts(self) -> ([f32; 4], [f32; 2], [f32; 4]) {
        let map = match self {
            Self::Identity => AffineMap::IDENTITY,
            Self::Moved(map) => map,
        };
        (map.linear, map.translation, map.inverse)
    }
}

fn multiply_linear([a, b, c, d]: [f32; 4], [e, f, g, h]: [f32; 4]) -> [f32; 4] {
    [a * e + b * g, a * f + b * h, c * e + d * g, c * f + d * h]
}

fn corner_bounds(rect: Rect, map: impl Fn([f32; 2]) -> [f32; 2]) -> Rect {
    let right = rect.x + rect.width;
    let bottom = rect.y + rect.height;
    quad_bounds([
        map([rect.x, rect.y]),
        map([right, rect.y]),
        map([rect.x, bottom]),
        map([right, bottom]),
    ])
}

pub(crate) fn rect_to_quad(rect: Rect) -> [[f32; 2]; 4] {
    [
        [rect.x, rect.y],
        [rect.x + rect.width, rect.y],
        [rect.x, rect.y + rect.height],
        [rect.x + rect.width, rect.y + rect.height],
    ]
}

// Exact 8-bit unorm byte for `value` in 0..=1 (`floor(c * 255 + 0.5)` in real
// arithmetic via `255*c = 256*c - c`).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "level is an integer in 0..=255"
)]
pub(crate) fn unorm8_byte(value: f32) -> u8 {
    let c = value.clamp(0.0, 1.0);
    let s = c * 256.0;
    let hi = s.floor();
    let lo = s - hi;
    let level = hi + f32::from((lo - 0.5) >= c) - f32::from((c - 0.5) > lo);
    level as u8
}

// Snaps `value` in 0..=1 to its exact 8-bit unorm level (`floor(c * 255 + 0.5) / 255`
// in real arithmetic via `255*c = 256*c - c`), used when `page_fill_color` turns a
// whole-page solid fill into a `LoadOp::Clear`.
pub(crate) fn snap_unorm8(value: f32) -> f32 {
    f32::from(unorm8_byte(value)) / 255.0
}

#[cfg(test)]
#[path = "tests/geometry_tests.rs"]
mod tests;
