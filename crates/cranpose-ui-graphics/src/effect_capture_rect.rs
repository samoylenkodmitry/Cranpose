use crate::{Rect, RenderEffect, float::is_finite_positive};

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ShaderPadding {
    pub(crate) outward: f32,
    pub(crate) inward: f32,
    pub(crate) device: f32,
}

impl ShaderPadding {
    pub(crate) fn total(self) -> f32 {
        self.outward + self.inward + self.device
    }

    pub(crate) fn same_bits(self, other: Self) -> bool {
        self.outward.to_bits() == other.outward.to_bits()
            && self.inward.to_bits() == other.inward.to_bits()
            && self.device.to_bits() == other.device.to_bits()
    }
}

pub(crate) fn nonnegative_finite(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn expand_xy(rect: Rect, dx: f32, dy: f32) -> Rect {
    Rect {
        x: rect.x - dx,
        y: rect.y - dy,
        width: rect.width + dx * 2.0,
        height: rect.height + dy * 2.0,
    }
}

fn expand_capture(effect: &RenderEffect, visible: Rect, layer_rect: Rect, scale: f32) -> Rect {
    match effect {
        RenderEffect::Blur {
            radius_x, radius_y, ..
        } => expand_xy(
            visible,
            nonnegative_finite(radius_x.abs()),
            nonnegative_finite(radius_y.abs()),
        ),
        RenderEffect::Offset { offset_x, offset_y } => expand_xy(
            visible,
            nonnegative_finite(offset_x.abs()),
            nonnegative_finite(offset_y.abs()),
        ),
        RenderEffect::Shader { shader } => {
            let padding = shader.padding;
            let mut rect = visible;
            let inward = nonnegative_finite(padding.inward * scale);
            if inward > 0.0 {
                let span = layer_rect.width.min(layer_rect.height).max(0.0);
                let overshoot = (inward - span).max(0.0);
                let bound = expand_xy(layer_rect, overshoot, overshoot);
                if let Some(inward_rect) = expand_xy(rect, inward, inward).intersect(bound) {
                    rect = rect.union(inward_rect);
                }
            }
            let outward = nonnegative_finite(padding.outward * scale + padding.device);
            expand_xy(rect, outward, outward)
        }
        RenderEffect::Chain { first, second } => {
            let mid = expand_capture(second, visible, layer_rect, scale);
            expand_capture(first, mid, layer_rect, scale)
        }
    }
}

/// Expands `visible` in device pixels to cover every source pixel `effect`
/// may read when rendering a layer whose device bounds are `layer_rect` at
/// `scale` device pixels per logical pixel.
pub fn effect_capture_rect(
    effect: &RenderEffect,
    visible: Rect,
    layer_rect: Rect,
    scale: f32,
) -> Rect {
    let scale = if is_finite_positive(scale) {
        scale
    } else {
        1.0
    };
    let expanded = expand_capture(effect, visible, layer_rect, scale);
    let (right_edge, bottom_edge) = (visible.x + visible.width, visible.y + visible.height);
    let left = whole_pixels(visible.x, expanded.x);
    let top = whole_pixels(visible.y, expanded.y);
    let right = whole_pixels(expanded.x + expanded.width, right_edge);
    let bottom = whole_pixels(expanded.y + expanded.height, bottom_edge);
    Rect {
        x: visible.x - left,
        y: visible.y - top,
        width: visible.width + left + right,
        height: visible.height + top + bottom,
    }
}

// The whole pixels that cover `from - to`, a margin the expansion added to
// an edge. Both edges carry the rounding of their position, so a margin of
// whole pixels can come out a hair over or under them, which depends on
// where the layer sits: a margin within that rounding of a whole pixel is
// that pixel, so a layer that moves keeps its capture size.
fn whole_pixels(from: f32, to: f32) -> f32 {
    let margin = (from - to).max(0.0);
    let whole = margin.round();
    let rounding = from.abs().max(to.abs()).max(1.0) * f32::EPSILON * 4.0;
    if (margin - whole).abs() <= rounding {
        whole
    } else {
        margin.ceil()
    }
}
