use cranpose_render_common::graph::quad_bounds;
use cranpose_ui_graphics::{Point, Rect, whole};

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
    if !root_scale.is_finite() || root_scale <= 0.0 {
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
    // Power-of-two scaling is exact in `f32`. Every target rounds halves away
    // from zero bit for bit identically to `f64::round`.
    let steps = DEVICE_SNAP_SUBPIXEL_STEPS;
    let scaled = value * steps;
    if !scaled.is_finite() {
        return value;
    }
    whole::round(scaled) / steps
}

#[inline(always)]
fn round_half_away(value: f64) -> f64 {
    #[cfg(target_arch = "wasm32")]
    {
        truncated_round(value)
    }
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        not(target_feature = "sse4.1")
    ))]
    {
        int_split_round(value)
    }
    #[cfg(not(any(
        target_arch = "wasm32",
        all(
            any(target_arch = "x86", target_arch = "x86_64"),
            not(target_feature = "sse4.1")
        )
    )))]
    {
        value.round()
    }
}

#[cfg(any(
    all(
        any(target_arch = "x86", target_arch = "x86_64"),
        not(target_feature = "sse4.1")
    ),
    test
))]
#[inline(always)]
fn int_split_round(value: f64) -> f64 {
    const WHOLE_FROM: f64 = 4_503_599_627_370_496.0;
    if value.abs() < WHOLE_FROM {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "magnitude is below 2^52, which fits in i64 without truncation"
        )]
        let whole = (value as i64) as f64;
        let fraction = value - whole;
        if fraction >= 0.5 {
            whole + 1.0
        } else if fraction <= -0.5 {
            whole - 1.0
        } else {
            whole.copysign(value)
        }
    } else {
        value
    }
}

#[cfg(any(target_arch = "wasm32", test))]
#[inline(always)]
fn truncated_round(value: f64) -> f64 {
    let whole = value.trunc();
    let rest = value - whole;
    if rest >= 0.5 {
        whole + 1.0
    } else if rest <= -0.5 {
        whole - 1.0
    } else {
        whole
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
    if !root_scale.is_finite() || root_scale <= 0.0 {
        return canonicalized_scaled_quad(quad, root_scale);
    }
    let origin = snapped_anchor_device_origin(anchor, root_scale);
    for [x, y] in &mut quad {
        *x = origin.x + canonicalize_device_coordinate((*x - anchor.origin.x) * root_scale);
        *y = origin.y + canonicalize_device_coordinate((*y - anchor.origin.y) * root_scale);
    }
    quad
}

fn snapped_anchor_device_axis(origin: f32, root_scale: f64, device_pixel_step: f64) -> f64 {
    let snap_units = f64::from(origin) * root_scale / device_pixel_step;
    let steps = f64::from(DEVICE_SNAP_SUBPIXEL_STEPS);
    let canonical_snap_units = round_half_away(snap_units * steps) / steps;
    round_half_away(canonical_snap_units) * device_pixel_step
}

pub(crate) fn snapped_anchor_device_origin(anchor: SnapAnchor, root_scale: f32) -> Point {
    if !root_scale.is_finite() || root_scale <= 0.0 {
        return Point::default();
    }
    let root_scale_f64 = f64::from(root_scale);
    let device_pixel_step_f64 = f64::from(anchor_device_pixel_step(anchor));
    let snapped = |origin: f32| {
        snapped_anchor_device_axis(origin, root_scale_f64, device_pixel_step_f64) as f32
    };
    Point::new(snapped(anchor.origin.x), snapped(anchor.origin.y))
}

fn anchor_device_pixel_step(anchor: SnapAnchor) -> f32 {
    if anchor.device_pixel_step.is_finite() && anchor.device_pixel_step > 0.0 {
        anchor.device_pixel_step
    } else {
        1.0
    }
}

pub(crate) fn snap_delta_for_anchor(anchor: SnapAnchor, root_scale: f32) -> Point {
    if !root_scale.is_finite() || root_scale <= 0.0 {
        return Point::default();
    }
    let device_pixel_step = anchor_device_pixel_step(anchor);
    #[cfg(not(target_arch = "wasm32"))]
    if device_pixel_step.to_bits() == 1.0_f32.to_bits()
        && (root_scale.to_bits() == 1.0_f32.to_bits() || root_scale.to_bits() == 2.0_f32.to_bits())
    {
        let x = anchor.origin.x;
        let y = anchor.origin.y;
        if x.abs() < 262_144.0 && y.abs() < 262_144.0 {
            let inv_scale = 1.0 / root_scale;
            let snap_axis = |origin: f32| {
                let scaled = origin * root_scale;
                let canonical =
                    whole::round(scaled * DEVICE_SNAP_SUBPIXEL_STEPS) / DEVICE_SNAP_SUBPIXEL_STEPS;
                let snapped = f64::from(whole::round(canonical)) * f64::from(inv_scale);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "anchor snap delta is at most half a pixel and fits in f32"
                )]
                let delta = (snapped - f64::from(origin)) as f32;
                delta
            };
            return Point::new(snap_axis(x), snap_axis(y));
        }
    }
    let root_scale_f64 = f64::from(root_scale);
    let device_pixel_step_f64 = f64::from(device_pixel_step);
    let snapped_axis_delta = |origin: f32| {
        let snapped_logical =
            snapped_anchor_device_axis(origin, root_scale_f64, device_pixel_step_f64)
                / root_scale_f64;
        (snapped_logical - f64::from(origin)) as f32
    };
    Point::new(
        snapped_axis_delta(anchor.origin.x),
        snapped_axis_delta(anchor.origin.y),
    )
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

/// Where a segment's device space lands in the device space of the target
/// it draws into: an invertible affine map, with the inverse the shape stage
/// maps fragments back through. Only a layer drawn in place under its rigid
/// transform moves its segments; every other segment keeps the identity,
/// and every consumer takes its untransformed arithmetic for that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SegmentTransform {
    linear: [f32; 4],
    translation: [f32; 2],
    inverse: [f32; 4],
}

impl SegmentTransform {
    pub(crate) const IDENTITY: Self = Self {
        linear: [1.0, 0.0, 0.0, 1.0],
        translation: [0.0, 0.0],
        inverse: [1.0, 0.0, 0.0, 1.0],
    };

    /// The map `p -> linear * p + translation`, `linear` row-major; `None`
    /// when `linear` is singular.
    pub(crate) fn affine(linear: [f32; 4], translation: [f32; 2]) -> Option<Self> {
        let [a, b, c, d] = linear;
        let determinant = a * d - b * c;
        if !determinant.is_finite() || determinant.abs() <= f32::EPSILON {
            return None;
        }
        let reciprocal = 1.0 / determinant;
        Some(Self {
            linear,
            translation,
            inverse: [
                d * reciprocal,
                -b * reciprocal,
                -c * reciprocal,
                a * reciprocal,
            ],
        })
    }

    pub(crate) fn is_identity(self) -> bool {
        self == Self::IDENTITY
    }

    // Whether the map turns or skews the edges of an upright rect.
    pub(crate) fn slants(self) -> bool {
        self.linear[1] != 0.0 || self.linear[2] != 0.0
    }

    pub(crate) fn bits(self) -> [u32; 6] {
        [
            self.linear[0].to_bits(),
            self.linear[1].to_bits(),
            self.linear[2].to_bits(),
            self.linear[3].to_bits(),
            self.translation[0].to_bits(),
            self.translation[1].to_bits(),
        ]
    }

    /// `self` applied first, then `outer`.
    pub(crate) fn then(self, outer: Self) -> Self {
        Self {
            linear: multiply_linear(outer.linear, self.linear),
            translation: outer.map(self.translation),
            inverse: multiply_linear(self.inverse, outer.inverse),
        }
    }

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

    /// The target-space bounds of a rect of the segment's device space.
    pub(crate) fn target_bounds(self, rect: Rect) -> Rect {
        corner_bounds(rect, |corner| self.map(corner))
    }

    /// The segment-space bounds of a rect of the target's device space.
    pub(crate) fn segment_bounds(self, rect: Rect) -> Rect {
        corner_bounds(rect, |corner| self.unmap(corner))
    }

    /// The linear part (row-major) and translation of the map, and the
    /// linear part of its inverse, as the viewport uniform carries them.
    pub(crate) fn uniform_parts(self) -> ([f32; 4], [f32; 2], [f32; 4]) {
        (self.linear, self.translation, self.inverse)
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
