//! The round corners of a layer's clip: two items around all that the layer
//! draws, which keep the pixels outside the corners.

use cranpose_render_common::scene_store::LayerRef;
use cranpose_ui_graphics::{CornerRadii, GraphicsLayer, LayerShape, Point, Rect};

use super::{RasterLayerMapping, backdrop_blur::resolve_layer_radii};
use crate::{
    backdrop::{BackdropDraw, BackdropWork},
    draw::snap_delta_for_anchor,
    scene::RasterScene,
};

// Whether the clip of the layer has round corners.
pub(super) fn is_round_clip(layer: &GraphicsLayer) -> bool {
    layer.clip
        && matches!(layer.shape, LayerShape::Rounded(shape) if shape.radii() != CornerRadii::default())
}

// Pushes `work` for the round corners of `layer`, whose content the scene
// cuts to `visual_clip` and snaps by `snap_anchor`. Out of line: few layers
// have a round clip.
#[inline(never)]
pub(super) fn push_round_corners(
    scene: &mut RasterScene,
    layer: LayerRef<'_>,
    mapping: &RasterLayerMapping<'_>,
    (visual_clip, snap_anchor): (Option<Rect>, Option<Point>),
    work: BackdropWork,
) {
    // The content of a container that moves it snaps by its offset, which
    // leaves the container's corners where they are.
    let snap = snap_anchor
        .filter(|_| !layer.translated_content_context())
        .map_or_default(snap_delta_for_anchor);
    scene.push_backdrop(BackdropDraw {
        rect: mapping.transformed_bounds.translate(snap.x, snap.y),
        snap_anchor: None,
        radii: resolve_layer_radii(
            layer.graphics_layer(),
            mapping.layer_bounds.local_bounds,
            mapping.scale_x,
            mapping.scale_y,
        ),
        clip: visual_clip,
        work,
    });
}
