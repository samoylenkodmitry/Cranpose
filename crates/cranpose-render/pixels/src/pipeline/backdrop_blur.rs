// Backdrop blur extraction and layer emission for `PixelsRenderer`.

use cranpose_render_common::scene_store::LayerRef;
use cranpose_ui_graphics::{CornerRadii, GraphicsLayer, LayerShape, Rect, RenderEffect};

use super::RasterLayerMapping;
use crate::{
    backdrop::{BackdropDraw, BackdropWork},
    scene::RasterScene,
    style::scale_corner_radii,
};

pub(super) fn is_backdrop_effect_supported(effect: &RenderEffect) -> bool {
    matches!(effect, RenderEffect::Blur { .. })
}

// Extracts the leading blur radii from a backdrop effect, including the
// `Blur.then(Shader)` chains emitted by `cranpose-liquid`.
pub(super) fn extract_backdrop_blur(effect: &RenderEffect) -> Option<(f32, f32)> {
    match effect {
        RenderEffect::Blur {
            radius_x, radius_y, ..
        } => {
            let (rx, ry) = (radius_x.max(0.0), radius_y.max(0.0));
            (rx.is_finite() && ry.is_finite() && (rx > 0.0 || ry > 0.0)).then_some((rx, ry))
        }
        RenderEffect::Chain { first, .. } => extract_backdrop_blur(first),
        RenderEffect::Offset { .. } | RenderEffect::Shader { .. } => None,
    }
}

pub(super) fn resolve_layer_radii(
    layer: &GraphicsLayer,
    local_bounds: Rect,
    scale_x: f32,
    scale_y: f32,
) -> Option<CornerRadii> {
    let LayerShape::Rounded(shape) = layer.shape else {
        return None;
    };
    let resolved = shape.resolve(local_bounds.width, local_bounds.height);
    let scale = scale_x.min(scale_y).max(0.0);
    let scaled = scale_corner_radii(resolved, scale);
    (scaled.top_left > 0.0
        || scaled.top_right > 0.0
        || scaled.bottom_right > 0.0
        || scaled.bottom_left > 0.0)
        .then_some(scaled)
}

#[inline(never)]
pub(super) fn push_backdrop_blur_of(
    scene: &mut RasterScene,
    layer: LayerRef<'_>,
    mapping: &RasterLayerMapping<'_>,
    visual_clip: Option<Rect>,
) {
    let graphics_layer = layer.graphics_layer();
    let Some(effect) = graphics_layer.backdrop_effect.as_ref() else {
        return;
    };
    if mapping.content_style.alpha <= 0.0 {
        return;
    }
    let Some((radius_x, radius_y)) = extract_backdrop_blur(effect) else {
        return;
    };
    let radii = resolve_layer_radii(
        graphics_layer,
        mapping.layer_bounds.local_bounds,
        mapping.scale_x,
        mapping.scale_y,
    );
    scene.push_backdrop(BackdropDraw {
        rect: mapping.transformed_bounds,
        snap_anchor: None,
        radii,
        clip: visual_clip,
        work: BackdropWork::Blur { radius_x, radius_y },
    });
}
