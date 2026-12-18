// Collecting simple leaf draws owned directly by their parent record: keeps
// each leaf's clipping, pixel-sensitivity propagation and rigid snap anchor
// identical to a standalone inline leaf record without allocating one.

use std::ops::Range;

use cranpose_render_common::scene_store::{Item, LayerRef, OwnedLeaf};
use cranpose_ui_graphics::{GraphicsLayer, Point, Rect};

use super::{
    WalkContext, push_content,
    rigid_snap::{ContentMotion, content_needs_rigid_snap, rigid_snap_anchor},
    shown::{Drawn, culled, outside_clip, record_drawn, record_hidden},
};
use crate::{
    scene::{ContentContext, SnapAnchor},
    scenes::SceneWriter,
};

// The leaves of `owned` from `first` on that follow one another from item
// `item` of their parent, and the item after the last of them.
pub(super) fn owned_run(
    owned: &[OwnedLeaf],
    first: usize,
    mut item: usize,
) -> (Range<usize>, usize) {
    let mut end = first;
    while let Some(leaf) = owned.get(end)
        && leaf.item_start() == item
    {
        item += leaf.item_len();
        end += 1;
    }
    (first..end, item)
}

// Collects `leaves`, simple leaf draws owned by `layer`; returns whether one
// of them draws pixel-sensitive content the walk wants to know of.
#[inline(never)]
pub(super) fn collect_owned_leaves(
    layer: LayerRef<'_>,
    leaves: &[OwnedLeaf],
    (content_offset, raw_items): (Point, &[Item]),
    (child_context, parent_content, allow_rigid_snap): (
        &WalkContext<'_>,
        &ContentContext<'_>,
        bool,
    ),
    out: &mut SceneWriter<'_>,
) -> bool {
    let wants_pixel_sensitive = child_context.settings.wants_pixel_sensitive;
    let translated = child_context.translated;
    let bank = out.bank();
    let mut any_pixel_sensitive = false;
    for &leaf in leaves {
        let range = leaf.item_range();
        let pixel_sensitive = leaf.pixel_sensitive();
        any_pixel_sensitive |= wants_pixel_sensitive && pixel_sensitive;
        if range.is_empty() {
            continue;
        }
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
            continue;
        }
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
        if let Some(slice) = raw_items.get(range) {
            for &raw in slice {
                push_content(bank, layer.resolve_item(raw), &leaf_content);
            }
        }
    }
    any_pixel_sensitive
}

// Collects `inline`, a node drawn in its parent's layer, under `context`,
// the walk of its parent's children, whose content `parent_content_offset`
// offsets: its content takes the place, clip and snap anchor a child layer
// that only moves would give it. Returns whether it draws pixel-sensitive
// content, when the walk wants to know.
pub(super) fn collect_inline(
    inline: LayerRef<'_>,
    parent_content_offset: Point,
    context: &WalkContext<'_>,
    out: &mut SceneWriter<'_>,
) -> bool {
    // A leaf holds no records, so the cull beneath it goes unused.
    if culled(inline, context.cull).is_none() {
        return false;
    }
    // A translation alone places a leaf, past its parent's content offset.
    let placement = inline.origin_in_parent();
    let origin = Point::new(
        placement.x + parent_content_offset.x,
        placement.y + parent_content_offset.y,
    );
    let offset = Point::new(context.offset.x + origin.x, context.offset.y + origin.y);
    let bounds = inline.node_rect().translate(offset.x, offset.y);
    if context
        .visual_clip
        .is_some_and(|clip| outside_clip(bounds, clip) && inline.draws_within_bounds())
    {
        record_hidden(inline, context, out);
        return context.settings.wants_pixel_sensitive && inline.own_draw_facts().pixel_sensitive;
    }
    record_drawn(inline, context, Drawn::LeafAt(offset), out);
    let translated = context.translated;
    let rigid = || rigid_snap_anchor(bounds, &GraphicsLayer::DEFAULT);
    let inherited = context
        .snap_anchor
        .or_else(|| translated.then(rigid).flatten());
    let anchor = inherited.or_else(|| {
        ((translated || !inline.motion_context_animated())
            && content_needs_rigid_snap(inline, ContentMotion::from(translated)))
        .then(rigid)
        .flatten()
    });
    let content = ContentContext {
        layer_bounds: bounds,
        local_layer: &GraphicsLayer::DEFAULT,
        visual_clip: context.visual_clip,
        rounding: context.rounding,
        anchor,
        motion_context_animated: inline.motion_context_animated() || translated,
    };
    let bank = out.bank();
    for &raw in inline.store().items(inline.id()) {
        push_content(bank, inline.resolve_item(raw), &content);
    }
    context.settings.wants_pixel_sensitive && inline.own_draw_facts().pixel_sensitive
}
