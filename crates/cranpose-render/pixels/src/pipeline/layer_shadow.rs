// A graphics layer's elevation shadow.

use cranpose_render_common::{
    layer_paint::LayerPaint,
    layer_shadow::{LayerShadowGeometry, ShadowLight, layer_shadow_geometry},
    layer_transform::layer_uniform_scale,
    style_shared::scale_corner_radii,
};
use cranpose_ui_graphics::{GraphicsLayer, LayerShape, Rect, RoundedCornerShape};

use super::RasterLayerBounds;
use crate::{scene::RasterScene, shadow::ShadowDraw};

pub(super) fn push_layer_shadow(
    scene: &mut RasterScene,
    layer: &GraphicsLayer,
    layer_bounds: RasterLayerBounds,
    transformed_bounds: Rect,
    clip: Option<Rect>,
    (light, paint): (ShadowLight, &LayerPaint),
) {
    if layer.shadow_elevation <= 0.0 {
        return;
    }
    let caster = match layer.shape {
        LayerShape::Rectangle => None,
        LayerShape::Rounded(shape) => {
            let scale = layer_uniform_scale(layer).max(0.1);
            let resolved = shape.resolve(
                layer_bounds.local_bounds.width,
                layer_bounds.local_bounds.height,
            );
            Some(RoundedCornerShape::with_radii(scale_corner_radii(
                resolved, scale,
            )))
        }
    };
    let geometry = layer_shadow_geometry(layer, transformed_bounds, caster, light);
    push_shadow_passes(scene, geometry, clip, paint);
}

pub(super) fn push_shadow_passes(
    scene: &mut RasterScene,
    geometry: LayerShadowGeometry,
    clip: Option<Rect>,
    paint: &LayerPaint,
) {
    for (shadow, color) in geometry.passes() {
        scene.push_shadow(ShadowDraw::elevation(shadow, paint.color(color), clip));
    }
}
