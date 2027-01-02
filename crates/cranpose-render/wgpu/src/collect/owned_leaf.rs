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
    shown::{Drawn, outside_clip, record_drawn, record_hidden, with_draw_slack},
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

// How a walk takes the leaves that one record draws itself.
#[derive(Clone, Copy)]
pub(super) struct LeafWalk<'a> {
    snap: LeafSnap,
    cull: Option<LeafCull<'a>>,
}

impl<'a> LeafWalk<'a> {
    // The walk of no leaves.
    pub(super) const EMPTY: Self = Self {
        snap: LeafSnap::TranslatedOnly,
        cull: None,
    };

    // The walk of the `leaves` leaves of `layer` under `context`.
    pub(super) fn of(layer: LayerRef<'_>, leaves: usize, context: &WalkContext<'a>) -> Self {
        Self {
            snap: LeafSnap::for_layer(layer, ContentMotion::from(context.translated)),
            cull: context
                .cull
                .map(|cull| cull.leaf_cull(layer.store(), layer.id(), leaves)),
        }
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

#[inline(never)]
pub(super) fn collect_owned_leaf(
    layer: LayerRef<'_>,
    leaf: OwnedLeaf,
    (content_offset, raw_items): (Point, &[Item]),
    (child_context, walk): (&WalkContext<'_>, LeafWalk<'_>),
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let range = leaf.item_range();
    let pixel_sensitive = leaf.pixel_sensitive();
    let wants_pixel_sensitive = child_context.settings.wants_pixel_sensitive && pixel_sensitive;
    if range.is_empty() {
        return wants_pixel_sensitive;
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
        return wants_pixel_sensitive;
    }
    if walk.cull.is_some_and(|cull| {
        leaf.draws_within_bounds() && cull.leaves_out(with_draw_slack(leaf_bounds))
    }) {
        return wants_pixel_sensitive;
    }
    let Some(slice) = raw_items.get(range) else {
        return wants_pixel_sensitive;
    };
    let translated = child_context.translated;
    let anchor = child_context.snap_anchor.or_else(|| {
        (translated || (walk.snap == LeafSnap::Allow && pixel_sensitive))
            .then(|| rigid_snap_anchor(leaf_bounds))
    });
    push_leaf_items(out.bank(), layer, slice, leaf_bounds, child_context, anchor);
    wants_pixel_sensitive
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
