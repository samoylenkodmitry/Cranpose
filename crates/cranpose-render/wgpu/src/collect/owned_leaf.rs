// Collecting simple leaf draws owned directly by their parent record: keeps
// each leaf's clipping, pixel-sensitivity propagation and rigid snap anchor
// identical to a standalone inline leaf record without allocating one.

use cranpose_render_common::scene_store::{LayerRef, OwnedLeaf};
use cranpose_ui_graphics::{GraphicsLayer, Point, Rect};

use super::{WalkContext, push_content, shown::outside_clip};
use crate::{
    scene::{ContentContext, SnapAnchor},
    scenes::SceneWriter,
};

#[inline(never)]
pub(super) fn collect_owned_leaf(
    layer: LayerRef<'_>,
    leaf: OwnedLeaf,
    (child_context, parent_content, allow_rigid_snap): (
        &WalkContext<'_>,
        &ContentContext<'_>,
        bool,
    ),
    out: &mut SceneWriter<'_>,
) -> bool {
    let range = leaf.item_range();
    let pixel_sensitive = leaf.pixel_sensitive();
    let wants_pixel_sensitive = child_context.settings.wants_pixel_sensitive && pixel_sensitive;
    if range.is_empty() {
        return wants_pixel_sensitive;
    }
    let content_offset = layer.content_offset();
    let origin = leaf.origin();
    let size = leaf.size();
    let leaf_bounds = Rect {
        x: child_context.offset.x + origin.x + content_offset.x,
        y: child_context.offset.y + origin.y + content_offset.y,
        width: size.width,
        height: size.height,
    };
    if child_context
        .visual_clip
        .is_some_and(|clip| outside_clip(leaf_bounds, clip) && leaf.draws_within_bounds())
    {
        return wants_pixel_sensitive;
    }
    let translated = child_context.translated;
    let anchor = child_context.snap_anchor.or_else(|| {
        (translated || (allow_rigid_snap && pixel_sensitive))
            .then(|| SnapAnchor::rigid(Point::new(leaf_bounds.x, leaf_bounds.y)))
    });
    let leaf_content = ContentContext {
        layer_bounds: leaf_bounds,
        local_layer: &GraphicsLayer::DEFAULT,
        visual_clip: child_context.visual_clip,
        rounding: child_context.rounding,
        anchor,
        motion_context_animated: parent_content.motion_context_animated,
    };
    let bank = out.bank();
    for item in layer.items_in(range) {
        push_content(bank, item, &leaf_content);
    }
    wants_pixel_sensitive
}
