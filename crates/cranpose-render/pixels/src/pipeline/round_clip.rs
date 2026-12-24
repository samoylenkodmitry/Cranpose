//! The round corners of a layer's clip: two items around all that the layer
//! draws, which keep the pixels outside the corners.

use cranpose_render_common::scene_store::LayerRef;
use cranpose_ui_graphics::{CornerRadii, GraphicsLayer, LayerShape};

use super::{PlacedLayer, backdrop_blur::resolve_layer_radii};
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

// Pushes `work` for the round corners of `layer`, which lies where `placed`
// says. Out of line: few layers have a round clip.
#[inline(never)]
pub(super) fn push_round_corners(
    scene: &mut RasterScene,
    layer: LayerRef<'_>,
    placed: &PlacedLayer<'_>,
    work: BackdropWork,
) {
    let mapping = placed.mapping;
    // The content of a container that moves it snaps by its offset, which
    // leaves the container's corners where they are.
    let snap = placed
        .snap_anchor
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
        clip: placed.visual_clip,
        work,
    });
}
