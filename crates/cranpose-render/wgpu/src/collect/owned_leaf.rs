// Collecting simple leaf draws owned directly by their parent record: keeps
// each leaf's clipping, pixel-sensitivity propagation and rigid snap anchor
// identical to a standalone inline leaf record without allocating one.

use cranpose_render_common::{
    graph::TextPrimitiveNode,
    layer_transform::corner_bounds,
    scene_store::{Item, ItemKind, LayerRef, OwnedLeaf},
};
use cranpose_ui_graphics::{GraphicsLayer, Point, Rect};

use super::{
    WalkContext,
    push_content::{push_content, push_text_node, run_placement_at},
    rigid_snap::{ContentMotion, content_needs_rigid_snap, rigid_snap_anchor},
    shown::{Drawn, outside_clip, record_drawn, record_hidden},
};
use crate::{
    scene::{ContentContext, RunDraw, SnapAnchor, TextDraw},
    scenes::{SceneBank, SceneWriter},
    target_state::LeafCull,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum LeafSnap {
    Allow,
    TranslatedOnly,
}

impl LeafSnap {
    #[inline]
    fn for_layer(layer: LayerRef<'_>, motion: ContentMotion) -> Self {
        if motion == ContentMotion::Translated || !layer.motion_context_animated() {
            Self::Allow
        } else {
            Self::TranslatedOnly
        }
    }
}

// From how many leaves on a walk tests each against the changed region. The
// test first looks up the region's parts near the record, which a few leaves
// do not pay for.
const MANY_LEAVES: usize = 4;

// The leaves that one record draws itself and a walk has still to take, in the
// order of their items.
pub(super) struct LeavesLeft<'l, 'c> {
    layer: LayerRef<'l>,
    leaves: &'l [OwnedLeaf],
    items: &'l [Item],
    content_offset: Point,
    snap: LeafSnap,
    cull: Option<LeafCull<'c>>,
}

impl<'l, 'c> LeavesLeft<'l, 'c> {
    // The leaves of `layer` under `context`, when it has some.
    #[inline]
    pub(super) fn of(layer: LayerRef<'l>, context: &WalkContext<'c>) -> Option<Self> {
        let leaves = layer.owned_leaves();
        (!leaves.is_empty()).then(|| Self::of_leaves(layer, leaves, context))
    }

    fn of_leaves(layer: LayerRef<'l>, leaves: &'l [OwnedLeaf], context: &WalkContext<'c>) -> Self {
        let content_offset = layer.content_offset();
        let cull = context
            .cull
            .filter(|_| leaves.len() >= MANY_LEAVES)
            .map(|cull| {
                let place = Point::new(
                    context.offset.x + content_offset.x,
                    context.offset.y + content_offset.y,
                );
                cull.leaf_cull(layer.store(), layer.id(), place)
            });
        Self {
            layer,
            leaves,
            items: layer.store().items(layer.id()),
            content_offset,
            snap: LeafSnap::for_layer(layer, ContentMotion::from(context.translated)),
            cull,
        }
    }

    // The item at which the next leaf starts.
    #[inline]
    pub(super) fn next_start(&self) -> Option<usize> {
        self.leaves.first().map(|leaf| leaf.item_start())
    }

    // Collects the leaves whose items follow one another from `position` on.
    // Returns the position after them and whether one of them is
    // pixel-sensitive, when the walk wants to know.
    #[inline]
    pub(super) fn collect_run(
        &mut self,
        mut position: usize,
        context: &WalkContext<'_>,
        out: &mut SceneWriter<'_, '_>,
    ) -> (usize, bool) {
        let mut pixel_sensitive = false;
        let mut leaves = self.leaves;
        while let Some((leaf, left)) = leaves.split_first()
            && leaf.item_start() == position
        {
            leaves = left;
            position += leaf.item_len();
            pixel_sensitive |= leaf.pixel_sensitive();
            if !self.cull.as_ref().is_some_and(|cull| cull.leaves_out(leaf)) {
                self.collect(*leaf, context, out);
            }
        }
        self.leaves = leaves;
        let wanted = context.settings.wants_pixel_sensitive;
        (position, wanted && pixel_sensitive)
    }

    #[inline(never)]
    pub(super) fn collect(
        &self,
        leaf: OwnedLeaf,
        context: &WalkContext<'_>,
        out: &mut SceneWriter<'_, '_>,
    ) {
        let (origin, size) = (leaf.origin(), leaf.size());
        let bounds = Rect {
            x: context.offset.x + origin.x + self.content_offset.x,
            y: context.offset.y + origin.y + self.content_offset.y,
            width: size.width,
            height: size.height,
        };
        if context
            .visual_clip
            .is_some_and(|clip| outside_clip(bounds, clip) && leaf.draws_within_bounds())
        {
            return;
        }
        let Some(items) = self.items.get(leaf.item_range()) else {
            return;
        };
        let anchor = context.snap_anchor.or_else(|| {
            (context.translated || (self.snap == LeafSnap::Allow && leaf.pixel_sensitive()))
                .then(|| rigid_snap_anchor(bounds))
        });
        push_leaf_items(out.bank(), self.layer, items, bounds, context, anchor);
    }
}

#[cold]
#[inline(never)]
fn push_text_node_slow(
    bank: &mut SceneBank,
    text: &TextPrimitiveNode,
    (bounds, layer_paint, visual_clip, anchor): (
        Rect,
        &GraphicsLayer,
        Option<Rect>,
        Option<SnapAnchor>,
    ),
) {
    push_text_node(bank, text, (bounds, layer_paint, visual_clip, anchor));
}

#[cold]
#[inline(never)]
fn push_leaf_fallback(
    bank: &mut SceneBank,
    layer: LayerRef<'_>,
    raw: Item,
    (bounds, context, anchor): (Rect, &WalkContext<'_>, Option<SnapAnchor>),
) {
    let content = ContentContext {
        layer_bounds: bounds,
        local_layer: context.settings.paint,
        visual_clip: context.visual_clip,
        rounding: context.rounding,
        anchor,
        motion_context_animated: layer.motion_context_animated() || context.translated,
    };
    push_content(bank, layer.resolve_item(raw), &content);
}

fn push_leaf_items(
    bank: &mut SceneBank,
    layer: LayerRef<'_>,
    slice: &[Item],
    bounds: Rect,
    context: &WalkContext<'_>,
    anchor: Option<SnapAnchor>,
) {
    let store = layer.store();
    let layer_paint = context.settings.paint;
    let visual_clip = context.visual_clip;
    let rounding = context.rounding;
    let mut needs_flush = true;
    let flush = |needs_flush: &mut bool, bank: &mut SceneBank| {
        if *needs_flush {
            bank.flush_loose();
            *needs_flush = false;
        }
    };
    for &raw in slice {
        match raw.kind() {
            ItemKind::Shape => {
                let shape = store.shapes(raw);
                if let Some(fill) = shape.as_solid_fill() {
                    flush(&mut needs_flush, bank);
                    bank.push_solid_fill_unflushed(
                        fill,
                        run_placement_at(bounds, layer_paint, visual_clip, rounding, anchor),
                    );
                } else if let Some(shapes) = shape.recorded() {
                    flush(&mut needs_flush, bank);
                    bank.push_run_unflushed(RunDraw::of_recorded(
                        shape.print(),
                        shapes,
                        run_placement_at(bounds, layer_paint, visual_clip, rounding, anchor),
                    ));
                }
            }
            ItemKind::Text => {
                flush(&mut needs_flush, bank);
                let text = store.text(raw);
                let paint = text.paint();
                if paint.plain && text.clip().is_none() {
                    let text_rect = corner_bounds(text.rect().translate(bounds.x, bounds.y));
                    bank.push_text_unflushed(TextDraw::plain_srgb8(
                        text,
                        paint,
                        text_rect,
                        anchor,
                        visual_clip,
                        layer_paint,
                    ));
                } else {
                    push_text_node_slow(bank, text, (bounds, layer_paint, visual_clip, anchor));
                    needs_flush = true;
                }
            }
            _ => {
                push_leaf_fallback(bank, layer, raw, (bounds, context, anchor));
                needs_flush = true;
            }
        }
    }
}

// Collects `inline`, a node drawn in its parent's layer, under `context`,
// the walk of its parent's children, whose content `parent_content_offset`
// offsets: its content takes the place, clip and snap anchor a child layer
// that only moves would give it. Returns whether it draws pixel-sensitive
// content, when the walk wants to know.
#[inline(never)]
pub(super) fn collect_inline(
    inline: LayerRef<'_>,
    parent_content_offset: Point,
    context: &WalkContext<'_>,
    out: &mut SceneWriter<'_, '_>,
) -> bool {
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
    let anchor = context.snap_anchor.or_else(|| {
        (translated
            || !inline.motion_context_animated()
                && content_needs_rigid_snap(inline, ContentMotion::Still))
        .then(|| rigid_snap_anchor(bounds))
    });
    push_leaf_items(
        out.bank(),
        inline,
        inline.store().items(inline.id()),
        bounds,
        context,
        anchor,
    );
    context.settings.wants_pixel_sensitive && inline.own_draw_facts().pixel_sensitive
}
