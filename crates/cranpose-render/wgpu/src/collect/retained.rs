// Retained flat-subtree grouping during an unculled collect walk: consecutive
// flat retainable siblings whose combined draw items fall in
// `MIN_CHUNK_ITEMS..=MAX_CHUNK_ITEMS` and stay strictly inside the viewport
// either skip straight to a cached GPU chunk or emit a `RetainedSpan` for
// `encode_pass` to compile and cache in place.

use cranpose_core::RecordRef;
use cranpose_render_common::{
    primitive_emit::resolve_clip,
    scene_store::{ItemRef, LayerRef, OwnedLeaf, Reach},
};
use cranpose_ui_graphics::{Point, Rect, float::is_finite_positive};

use super::{
    LayerMotion, Visit, WalkContext, WalkSettings, collect_child, collect_inline,
    content_context_for,
    owned_leaf::{LeafSnap, collect_owned_leaf},
    push_content::push_content,
    rigid_snap::ContentMotion,
};
use crate::{
    retained_pass::{RetainedCatalog, RetainedChunkRef, RetainedKeyBuilder, RetainedSpan},
    scene::ContentContext,
    scenes::SceneWriter,
    target_state::{ShownValidity, TargetSetting},
};

const MIN_CHUNK_ITEMS: u32 = 128;
const MAX_CHUNK_ITEMS: u32 = 16_384;
const VIEWPORT_EDGE_MARGIN_PX: f32 = 1.0;

// Power-of-two sibling grid stride chosen from a member's draw item count so
// every intact block holds at least `MIN_CHUNK_ITEMS` items and mutations stay
// confined to their own aligned block without shifting later chunk boundaries.
fn block_stride(member_items: u32) -> usize {
    if member_items >= 512 {
        usize::MAX
    } else if member_items <= 8 {
        128
    } else if member_items <= 32 {
        16
    } else {
        4
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetainedSkip {
    Allow,
    Recompile,
}

#[derive(Clone, Copy)]
pub(crate) struct RetainedCollect<'a> {
    pub(crate) catalog: &'a RetainedCatalog,
    pub(crate) shown: Option<ShownValidity<'a>>,
    pub(crate) viewport: (u32, u32),
    pub(crate) root_scale: f32,
    pub(crate) setting: Option<TargetSetting>,
    pub(crate) allow_skip: RetainedSkip,
}

#[inline]
pub(super) fn try_collect_retained(
    visit: &Visit<'_>,
    content_offset: Point,
    (context, child_context, translated): (&WalkContext<'_>, &WalkContext<'_>, bool),
    motion: &mut LayerMotion,
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let Some(retained) = context.settings.retained else {
        return false;
    };
    if context.cull.is_some()
        || context.rounding.is_some()
        || context.settings.wants_pixel_sensitive
        || translated
        || visit.layer.item_count() == 0
        || visit
            .layer
            .cached_subtree_items()
            .is_some_and(|count| u32::from(count) < MIN_CHUNK_ITEMS)
    {
        return false;
    }
    collect_retained_items(
        visit,
        content_offset,
        (child_context, retained),
        motion,
        out,
    );
    true
}

struct RetainedGroup {
    end: usize,
    items: u32,
    bounds: Rect,
    first_record: RecordRef,
    key: Option<crate::retained_pass::RetainedChunkKey>,
}

fn build_group_key(
    layer: LayerRef<'_>,
    range: std::ops::Range<usize>,
    content_offset: Point,
    (child_context, retained): (&WalkContext<'_>, RetainedCollect<'_>),
) -> Option<crate::retained_pass::RetainedChunkKey> {
    let mut key_builder = RetainedKeyBuilder::new(
        layer.store().id(),
        retained.root_scale,
        child_context.offset,
        child_context.visual_clip,
        child_context.snap_anchor,
        content_offset,
        u8::from(child_context.translated),
    );
    for pos in range {
        let item = layer.item(pos)?;
        let (child, is_leaf) = match item {
            ItemRef::Layer(child) => (child, false),
            ItemRef::Leaf(child) => (child, true),
            _ => return None,
        };
        key_builder.push_member(
            child.changes(),
            child.origin(),
            child.content_offset(),
            u8::from(is_leaf),
        );
    }
    key_builder.finish()
}

fn scan_retained_group(
    layer: LayerRef<'_>,
    index: usize,
    (content_offset, layer_mutated): (Point, bool),
    (first_child, first_items, first_bounds): (LayerRef<'_>, u32, Rect),
    (child_context, retained): (&WalkContext<'_>, RetainedCollect<'_>),
) -> RetainedGroup {
    let first_record = first_child.store().record_ref(first_child.id());
    let stride = block_stride(first_items);
    let current_update = child_context.settings.update;
    let first_fresh = first_child.changes().changed_in(current_update);
    let total = layer.item_count();
    let mut items = first_items;
    let mut bounds = first_bounds;
    let mut end = index + 1;
    while end < total {
        if stride != usize::MAX && end.is_multiple_of(stride) {
            break;
        }
        let Some(next_item) = layer.item(end) else {
            break;
        };
        let Some((next_child, next_items, next_bounds)) =
            eligible_member(next_item, layer_mutated, child_context, retained)
        else {
            break;
        };
        if block_stride(next_items) != stride
            || next_child.changes().changed_in(current_update) != first_fresh
            || items.saturating_add(next_items) > MAX_CHUNK_ITEMS
        {
            break;
        }
        items += next_items;
        bounds = bounds.union(next_bounds);
        end += 1;
    }
    let partial_grid = stride != usize::MAX
        && layer.changes().changed_in(current_update)
        && (end - index) > 1
        && !(index.is_multiple_of(stride) && (end.is_multiple_of(stride) || end == total));
    let key = (!partial_grid && items >= MIN_CHUNK_ITEMS)
        .then(|| build_group_key(layer, index..end, content_offset, (child_context, retained)));
    RetainedGroup {
        end,
        items,
        bounds,
        first_record,
        key: key.flatten(),
    }
}

fn collect_range(
    layer: LayerRef<'_>,
    range: std::ops::Range<usize>,
    content_offset: Point,
    (context, content): (&WalkContext<'_>, &ContentContext<'_>),
    motion: &mut LayerMotion,
    out: &mut SceneWriter<'_, '_>,
) {
    for pos in range {
        if let Some(member) = layer.item(pos) {
            collect_one(member, content_offset, (context, content), motion, out);
        }
    }
}

fn emit_retained_span(
    layer: LayerRef<'_>,
    range: std::ops::Range<usize>,
    content_offset: Point,
    (key, first_record): (crate::retained_pass::RetainedChunkKey, RecordRef),
    (child_context, content): (&WalkContext<'_>, &ContentContext<'_>),
    (motion, out): (&mut LayerMotion, &mut SceneWriter<'_, '_>),
) {
    out.bank().flush_loose();
    let op_start = out.draw_ops().len();
    let before = NonFlatCounts::of(out);
    let span_settings = WalkSettings {
        retained: None,
        ..*child_context.settings
    };
    let span_context = WalkContext {
        settings: &span_settings,
        ..*child_context
    };
    collect_range(
        layer,
        range,
        content_offset,
        (&span_context, content),
        motion,
        out,
    );
    out.bank().flush_loose();
    let op_end = out.draw_ops().len();
    if op_end > op_start && before == NonFlatCounts::of(out) {
        out.push_retained_span(RetainedSpan {
            key,
            op_start,
            op_end,
            first_record,
            compiled_origin_px: None,
        });
    }
}

fn consume_owned_leaves(
    layer: LayerRef<'_>,
    owned: &[OwnedLeaf],
    (leaf_cursor, index): (&mut usize, &mut usize),
    (child_context, snap): (&WalkContext<'_>, LeafSnap),
    out: &mut SceneWriter<'_, '_>,
) {
    while *leaf_cursor < owned.len() && owned[*leaf_cursor].item_start() == *index {
        let leaf = owned[*leaf_cursor];
        *leaf_cursor += 1;
        collect_owned_leaf(
            layer,
            leaf,
            (layer.content_offset(), layer.store().items(layer.id())),
            (child_context, snap),
            out,
        );
        *index += leaf.item_len();
    }
}

fn collect_ineligible_item(
    item: ItemRef<'_>,
    content_offset: Point,
    (child_context, plain_context, content): (
        &WalkContext<'_>,
        &WalkContext<'_>,
        &ContentContext<'_>,
    ),
    motion: &mut LayerMotion,
    out: &mut SceneWriter<'_, '_>,
) {
    let item_context = match item {
        ItemRef::Layer(child)
            if child.item_count() == 0
                || (child.was_mutated()
                    && child.changes().placed_in(child_context.settings.update))
                || child
                    .cached_subtree_items()
                    .is_some_and(|count| u32::from(count) < MIN_CHUNK_ITEMS) =>
        {
            plain_context
        }
        _ => child_context,
    };
    collect_one(item, content_offset, (item_context, content), motion, out);
}

#[inline(never)]
fn collect_retained_items(
    visit: &Visit<'_>,
    content_offset: Point,
    (child_context, retained): (&WalkContext<'_>, RetainedCollect<'_>),
    motion: &mut LayerMotion,
    out: &mut SceneWriter<'_, '_>,
) {
    let layer = visit.layer;
    let content_ctx = content_context_for(visit, child_context);
    let content = &content_ctx;
    let total = layer.item_count();
    let layer_mutated = layer.was_mutated();
    let plain_settings = WalkSettings {
        retained: None,
        ..*child_context.settings
    };
    let plain_context = WalkContext {
        settings: &plain_settings,
        ..*child_context
    };
    let owned = layer.owned_leaves();
    let snap = LeafSnap::for_layer(layer, ContentMotion::from(child_context.translated));
    let mut leaf_cursor = 0usize;
    let mut index = 0;
    let mut emitted_chunk = false;
    while index < total {
        consume_owned_leaves(
            layer,
            owned,
            (&mut leaf_cursor, &mut index),
            (child_context, snap),
            out,
        );
        let Some(item) = layer.item(index) else {
            break;
        };
        let Some(first) = eligible_member(item, layer_mutated, child_context, retained) else {
            collect_ineligible_item(
                item,
                content_offset,
                (child_context, &plain_context, content),
                motion,
                out,
            );
            index += 1;
            continue;
        };
        let group = scan_retained_group(
            layer,
            index,
            (content_offset, layer_mutated),
            first,
            (child_context, retained),
        );
        let Some(key) = group.key else {
            collect_range(
                layer,
                index..group.end,
                content_offset,
                (&plain_context, content),
                motion,
                out,
            );
            index = group.end;
            continue;
        };
        emitted_chunk = true;
        if let Some(meta) = can_skip_chunk(
            group.first_record,
            key,
            group.bounds,
            child_context,
            retained,
        ) {
            out.bank().push_retained_chunk(RetainedChunkRef {
                key,
                bounds: group.bounds,
                has_occluders: meta.has_occluders,
                depth_span: meta.depth_span,
                item_count: group.items,
                replay_origin_px: [0.0, 0.0],
                replay_clip: None,
            });
            index = group.end;
            continue;
        }
        emit_retained_span(
            layer,
            index..group.end,
            content_offset,
            (key, group.first_record),
            (child_context, content),
            (motion, out),
        );
        index = group.end;
    }
    if total == 1 && !emitted_chunk {
        cache_small_single_item_facts(layer);
    }
}

#[cold]
#[inline(never)]
fn cache_small_single_item_facts(layer: LayerRef<'_>) {
    let child_below_min = match layer.item(0) {
        Some(ItemRef::Layer(child) | ItemRef::Leaf(child)) => child
            .cached_subtree_items()
            .is_some_and(|count| u32::from(count) < MIN_CHUNK_ITEMS),
        _ => true,
    };
    if child_below_min && layer.cached_subtree_items().is_none() {
        let _: (bool, u16) = layer.flat_retainable_items();
    }
}

#[derive(PartialEq, Eq)]
struct NonFlatCounts {
    children: usize,
    images: usize,
    shadows: usize,
    rrect_shadows: usize,
    effects: usize,
    backdrops: usize,
}

impl NonFlatCounts {
    fn of(out: &mut SceneWriter<'_, '_>) -> Self {
        Self {
            children: out.children().len(),
            images: out.images().len(),
            shadows: out.shadow_draws().len(),
            rrect_shadows: out.rrect_shadows().len(),
            effects: out.effect_layers().len(),
            backdrops: out.backdrop_layers().len(),
        }
    }
}

fn collect_one(
    item: ItemRef<'_>,
    content_offset: Point,
    (child_context, content): (&WalkContext<'_>, &ContentContext<'_>),
    motion: &mut LayerMotion,
    out: &mut SceneWriter<'_, '_>,
) {
    match item {
        ItemRef::Layer(child_layer) => {
            collect_child(child_layer, motion, child_context, out);
        }
        ItemRef::Leaf(inline) => {
            collect_inline(inline, content_offset, child_context, out);
        }
        ItemRef::Draw(_) | ItemRef::Text(_) | ItemRef::Run(_) | ItemRef::Shape(_) => {
            push_content(out.bank(), item, content);
        }
    }
}

#[inline]
fn eligible_member<'a>(
    item: ItemRef<'a>,
    layer_mutated: bool,
    context: &WalkContext<'_>,
    retained: RetainedCollect<'_>,
) -> Option<(LayerRef<'a>, u32, Rect)> {
    let (child, is_leaf) = match item {
        ItemRef::Layer(child) => (child, false),
        ItemRef::Leaf(child) => (child, true),
        ItemRef::Draw(_) | ItemRef::Text(_) | ItemRef::Run(_) | ItemRef::Shape(_) => return None,
    };
    let update = context.settings.update;
    let changes = child.changes();
    if changes.changed_in(update)
        && (child.was_mutated()
            || layer_mutated
            || (!is_leaf && changes.descendant_only_changed_in(update)))
    {
        return None;
    }
    let (flat, sub_items) = child.flat_retainable_items();
    let sub_items = u32::from(sub_items);
    if !flat || sub_items == 0 || sub_items > MAX_CHUNK_ITEMS {
        return None;
    }
    let extent = child.extent();
    if extent.caster.is_some() {
        return None;
    }
    let Reach::Finite(local) = extent.reach else {
        return None;
    };
    let translated = local.translate(context.offset.x, context.offset.y);
    let bounds = resolve_clip(context.visual_clip, Some(translated))?;
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return None;
    }
    if !bounds_within_viewport(bounds, retained.viewport, retained.root_scale) {
        return None;
    }
    Some((child, sub_items, bounds))
}

fn bounds_within_viewport(bounds: Rect, viewport: (u32, u32), root_scale: f32) -> bool {
    if !is_finite_positive(root_scale) {
        return false;
    }
    let right = (bounds.x + bounds.width) * root_scale + VIEWPORT_EDGE_MARGIN_PX;
    let bottom = (bounds.y + bounds.height) * root_scale + VIEWPORT_EDGE_MARGIN_PX;
    bounds.x >= 0.0 && bounds.y >= 0.0 && right <= viewport.0 as f32 && bottom <= viewport.1 as f32
}

fn can_skip_chunk(
    first_record: RecordRef,
    key: crate::retained_pass::RetainedChunkKey,
    bounds: Rect,
    context: &WalkContext<'_>,
    retained: RetainedCollect<'_>,
) -> Option<crate::retained_pass::RetainedChunkMeta> {
    if retained.allow_skip != RetainedSkip::Allow {
        return None;
    }
    let meta = retained.catalog.lookup(key)?;
    if context.settings.shown.is_some() {
        let target = retained.shown?;
        let setting = retained.setting?;
        if !target.valid_for_chunk(first_record, key, bounds, setting) {
            return None;
        }
    }
    Some(meta)
}

#[cfg(not(target_arch = "wasm32"))]
const MOVING_MIN_CHUNK_ITEMS: u32 = 32;

#[cfg(not(target_arch = "wasm32"))]
fn rect_strictly_within(inner: Rect, outer: Rect, margin: f32) -> bool {
    inner.x >= outer.x + margin
        && inner.y >= outer.y + margin
        && inner.x + inner.width <= outer.x + outer.width - margin
        && inner.y + inner.height <= outer.y + outer.height - margin
}

#[cfg(not(target_arch = "wasm32"))]
fn whole_device_origin(
    child_offset: Point,
    child_anchor: Option<crate::scene::SnapAnchor>,
    root_scale: f32,
) -> Option<[f32; 2]> {
    if !is_finite_positive(root_scale) {
        return None;
    }
    let snap_delta = child_anchor.map_or(Point::default(), |anchor| {
        crate::geometry::snap_delta_for_anchor(anchor, root_scale)
    });
    let px = (child_offset.x + snap_delta.x) * root_scale;
    let py = (child_offset.y + snap_delta.y) * root_scale;
    let rx = px.round();
    let ry = py.round();
    ((px - rx).abs() <= 1e-3 && (py - ry).abs() <= 1e-3).then_some([rx, ry])
}

#[cfg(not(target_arch = "wasm32"))]
fn moving_layer_key_and_items(
    child: LayerRef<'_>,
    kind: super::ChildGraphics,
    context: &WalkContext<'_>,
    root_scale: f32,
) -> Option<(crate::retained_pass::RetainedChunkKey, u32)> {
    let update = context.settings.update;
    let record = child.store().record_ref(child.id());
    let translated = u8::from(context.translated || child.translated_content_context());
    if kind == super::ChildGraphics::Default {
        if child.changes().subtree_changed_in(update) {
            return None;
        }
        let (flat, sub_items) = child.flat_retainable_items();
        let sub_items = u32::from(sub_items);
        if !flat || !(MOVING_MIN_CHUNK_ITEMS..=MAX_CHUNK_ITEMS).contains(&sub_items) {
            return None;
        }
        let key = RetainedKeyBuilder::for_moving_layer(
            child.store().id(),
            root_scale,
            record,
            child.changes().subtree_update(),
            child.content_offset(),
            translated,
        );
        return Some((key, sub_items));
    }
    // Pure-translation GraphicsLayer container (e.g. a resting Card whose
    // children are flat retainable and unmutated).
    if child.item_count() == 0 || !child.owned_leaves().is_empty() || child.own_draw_facts().drawn {
        return None;
    }
    let mut builder = RetainedKeyBuilder::new_moving(
        child.store().id(),
        root_scale,
        record,
        child.content_offset(),
        translated,
    );
    let mut total_items = 0u32;
    for pos in 0..child.item_count() {
        let item = child.item(pos)?;
        let (sub, is_leaf) = match item {
            ItemRef::Layer(sub) => (sub, false),
            ItemRef::Leaf(sub) => (sub, true),
            _ => return None,
        };
        if sub.changes().subtree_changed_in(update) {
            return None;
        }
        let (flat, items) = sub.flat_retainable_items();
        let items = u32::from(items);
        if !flat || items == 0 {
            return None;
        }
        total_items = total_items.saturating_add(items);
        if total_items > MAX_CHUNK_ITEMS {
            return None;
        }
        builder.push_moving_child(
            sub.store().record_ref(sub.id()),
            sub.changes().subtree_update(),
            sub.origin(),
            sub.content_offset(),
            u8::from(is_leaf),
        );
    }
    if total_items < MOVING_MIN_CHUNK_ITEMS {
        return None;
    }
    Some((builder.finish()?, total_items))
}

#[cfg(not(target_arch = "wasm32"))]
fn emit_moving_retained_span(
    visit: &Visit<'_>,
    (key, origin_px): (crate::retained_pass::RetainedChunkKey, [f32; 2]),
    (child_offset, child_anchor, shadows_from): (
        Point,
        Option<crate::scene::SnapAnchor>,
        crate::scenes::ShadowMark,
    ),
    context: &WalkContext<'_>,
    motion: &mut LayerMotion,
    out: &mut SceneWriter<'_, '_>,
) {
    let child = visit.layer;
    super::shown::record_drawn(
        child,
        context,
        super::shown::Drawn::Composite(shadows_from),
        out,
    );
    out.bank().flush_loose();
    let op_start = out.draw_ops().len();
    let before = NonFlatCounts::of(out);
    let span_settings = WalkSettings {
        retained: None,
        shown: None,
        ..*context.settings
    };
    let span_context = WalkContext {
        offset: child_offset,
        visual_clip: None,
        rounding: None,
        snap_anchor: child_anchor,
        translated: context.translated,
        settings: &span_settings,
        cull: None,
    };
    let _ = super::collect_content(visit, motion, &span_context, super::LayerClip::Applied, out);
    out.bank().flush_loose();
    let op_end = out.draw_ops().len();
    if op_end > op_start && before == NonFlatCounts::of(out) {
        out.push_retained_span(RetainedSpan {
            key,
            op_start,
            op_end,
            first_record: child.store().record_ref(child.id()),
            compiled_origin_px: Some(origin_px),
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn try_collect_moving_layer(
    visit: &Visit<'_>,
    kind: super::ChildGraphics,
    (child_offset, child_anchor, shadows_from): (
        Point,
        Option<crate::scene::SnapAnchor>,
        crate::scenes::ShadowMark,
    ),
    context: &WalkContext<'_>,
    motion: &mut LayerMotion,
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let Some(retained) = context.settings.retained else {
        return false;
    };
    if context.cull.is_none()
        || context.rounding.is_some()
        || context.settings.wants_pixel_sensitive
        || context.settings.in_space
        || visit.visual_clip().is_some()
    {
        return false;
    }
    let child = visit.layer;
    let extent = child.extent();
    let Reach::Finite(local) = extent.reach else {
        return false;
    };
    if extent.caster.is_some() {
        return false;
    }
    let Some(origin_px) = whole_device_origin(child_offset, child_anchor, retained.root_scale)
    else {
        return false;
    };
    let Some((key, item_count)) =
        moving_layer_key_and_items(child, kind, context, retained.root_scale)
    else {
        return false;
    };
    let world_reach = local.translate(child_offset.x, child_offset.y);
    let Some(clipped_bounds) = resolve_clip(context.visual_clip, Some(world_reach)) else {
        return false;
    };
    if clipped_bounds.width <= 0.0 || clipped_bounds.height <= 0.0 {
        return false;
    }
    let replay_clip = context.visual_clip.and_then(|clip| {
        crate::scissor::scissor_in_target(
            (
                clip.x * retained.root_scale,
                clip.y * retained.root_scale,
                clip.width * retained.root_scale,
                clip.height * retained.root_scale,
            ),
            retained.viewport,
            [0.0, 0.0],
        )
    });
    if context.visual_clip.is_some() && replay_clip.is_none() {
        return false;
    }
    if retained.allow_skip == RetainedSkip::Allow
        && let Some(meta) = retained.catalog.lookup(key)
    {
        super::shown::record_drawn(
            child,
            context,
            super::shown::Drawn::Composite(shadows_from),
            out,
        );
        out.bank().push_retained_chunk(RetainedChunkRef {
            key,
            bounds: clipped_bounds,
            has_occluders: meta.has_occluders,
            depth_span: meta.depth_span,
            item_count,
            replay_origin_px: origin_px,
            replay_clip,
        });
        return true;
    }
    if !child.changes().placed_in(context.settings.update)
        || !bounds_within_viewport(world_reach, retained.viewport, retained.root_scale)
        || context
            .visual_clip
            .is_some_and(|clip| !rect_strictly_within(world_reach, clip, 1.0))
    {
        return false;
    }
    emit_moving_retained_span(
        visit,
        (key, origin_px),
        (child_offset, child_anchor, shadows_from),
        context,
        motion,
        out,
    );
    true
}
