// Simple leaf nodes owned directly by their parent record: eligibility,
// one-pass lowering into the parent's item span and in-place updates.

use cranpose_core::{MemoryApplier, NodeId, RecordId};
#[cfg(feature = "window-damage")]
use cranpose_ui::Rect;
use cranpose_ui::{DrawCommand, Point, Size};

use super::{
    Level, LowerContext, OwnDraws, SnapshotNodeData,
    direct_layer::{
        DirectOutcome, DirectScratch, LowerChildren, RecordFreshness, begin_direct_layer,
        complete_direct_layer,
    },
    draw_recording::{background_item_with_coverage, text_item},
    inline_leaf::{lowers_inline, write_leaf_child},
    read_placed_node_data,
    text_node::{TextNodeParts, refresh_text_node},
};
#[cfg(feature = "window-damage")]
use crate::graph::{CONTAINED_DRAW_SLACK, inflate_rect, rect_within};
use crate::{
    NodeUpdate,
    scene_store::{
        Item, ItemKind, LayerHead, LayerRef, OwnedLeaf, OwnedLeafFlags, OwnedLeafRef, Reach,
        RecordKind, RecordSeed, SceneStore,
    },
};

const MAX_OWNED_LEAF_ITEMS: usize = 0x3FFF;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum LeafOwnership {
    Allowed,
    #[default]
    Disallowed,
}

impl LeafOwnership {
    #[inline]
    pub(super) fn from_head(head: &LayerHead<'_>) -> Self {
        if !head.translated_content_context {
            Self::Allowed
        } else {
            Self::Disallowed
        }
    }

    #[inline]
    pub(super) fn from_layer(layer: LayerRef<'_>) -> Self {
        if !layer.translated_content_context() {
            Self::Allowed
        } else {
            Self::Disallowed
        }
    }

    #[inline]
    pub(super) fn from_layout(slices: &cranpose_ui::ModifierNodeSlices) -> Self {
        if !slices.translated_content_context() {
            Self::Allowed
        } else {
            Self::Disallowed
        }
    }
}

// Whether an already-checked inline leaf `data` can live directly in its
// parent's item span.
#[inline]
fn can_own_inline_in_parent(
    data: &SnapshotNodeData<'_>,
    node_id: NodeId,
    ownership: LeafOwnership,
) -> bool {
    ownership == LeafOwnership::Allowed
        && node_id.0 <= u32::MAX as usize
        && !data.modifier_slices.motion_context_animated()
        && data.layout_state.content_offset() == Point::default()
        && data
            .modifier_slices
            .draw_commands()
            .iter()
            .all(|command| matches!(command, DrawCommand::Background(_)))
}

// Whether `node_id` of `data` can live directly in its parent's item span.
pub(super) fn can_own_in_parent(
    data: &SnapshotNodeData<'_>,
    node_id: NodeId,
    ownership: LeafOwnership,
) -> bool {
    ownership == LeafOwnership::Allowed
        && lowers_inline(data)
        && can_own_inline_in_parent(data, node_id, ownership)
}

// Whether an owned leaf of `data` fits compact item-index limits at
// `item_start` in its parent's item span.
fn fits_owned_slot(data: &SnapshotNodeData<'_>, item_start: usize) -> bool {
    let max_items =
        data.modifier_slices.draw_commands().len() + usize::from(data.modifier_slices.has_text());
    item_start <= u16::MAX as usize && max_items <= MAX_OWNED_LEAF_ITEMS
}

#[cfg(feature = "window-damage")]
fn leaf_bounds(size: Size) -> Rect {
    inflate_rect(
        Rect {
            x: 0.0,
            y: 0.0,
            width: size.width,
            height: size.height,
        },
        CONTAINED_DRAW_SLACK,
    )
}

#[cfg(feature = "window-damage")]
fn text_contained(store: &SceneStore, item: Item, size: Size) -> bool {
    store.text(item).draws_within(leaf_bounds(size))
}

#[cfg(not(feature = "window-damage"))]
fn text_contained(_store: &SceneStore, _item: Item, _size: Size) -> bool {
    false
}

// Writes the draws and text of a parent-owned leaf directly into `list` in
// leaf-local coordinates, reusing items from `own` when updating in place, and
// returns its `OwnedLeaf` descriptor alongside its leaf-local reach.
#[inline(never)]
fn write_owned_leaf_items(
    store: &mut SceneStore,
    (list, own): (&mut Vec<Item>, &mut OwnDraws<'_>),
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
    recorded_start: usize,
) -> (OwnedLeaf, Reach) {
    let slices = &data.modifier_slices;
    let size = data.layout_state.size();
    write_owned_leaf_with_text(
        store,
        (list, own),
        node_id,
        data,
        recorded_start,
        |store, own| {
            slices
                .has_text()
                .then(|| text_item(store, own, (node_id, slices), size))
                .flatten()
        },
    )
}

#[inline]
fn write_owned_leaf_with_text(
    store: &mut SceneStore,
    (list, own): (&mut Vec<Item>, &mut OwnDraws<'_>),
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
    recorded_start: usize,
    make_text_item: impl FnOnce(&mut SceneStore, &mut OwnDraws<'_>) -> Option<Item>,
) -> (OwnedLeaf, Reach) {
    let origin = data.layout_state.position();
    let size = data.layout_state.size();
    let slices = &data.modifier_slices;
    let start_in_list = list.len();
    #[cfg(feature = "window-damage")]
    let bounds = leaf_bounds(size);
    #[cfg(feature = "window-damage")]
    let mut contained = true;
    #[cfg(not(feature = "window-damage"))]
    let contained = false;
    #[cfg(feature = "window-damage")]
    let mut leaf_reach = Reach::Empty;
    #[cfg(not(feature = "window-damage"))]
    let leaf_reach = Reach::Empty;
    for command in slices.draw_commands() {
        if let DrawCommand::Background(background) = command {
            let (item, coverage) = background_item_with_coverage(store, own, background, size);
            #[cfg(feature = "window-damage")]
            {
                if let Some(covered) = coverage {
                    leaf_reach = leaf_reach.union(Reach::Finite(covered));
                    if contained {
                        contained = rect_within(covered, bounds);
                    }
                }
            }
            #[cfg(not(feature = "window-damage"))]
            let _ = coverage;
            list.push(item);
        }
    }
    let mut pixel_sensitive = false;
    if let Some(item) = make_text_item(store, own) {
        pixel_sensitive = true;
        #[cfg(feature = "window-damage")]
        {
            let draw_bounds = store.text(item).draw_bounds();
            leaf_reach = leaf_reach.union(Reach::of(draw_bounds));
            if contained {
                contained = draw_bounds.is_some_and(|drawn| rect_within(drawn, bounds));
            }
        }
        list.push(item);
    }
    let item_len = list.len() - start_in_list;
    let leaf = OwnedLeaf::new(
        node_id,
        origin,
        size,
        recorded_start,
        item_len,
        OwnedLeafFlags {
            pixel_sensitive,
            contained,
        },
    )
    .expect("fits_owned_slot verified node, start and length bounds");
    (leaf, leaf_reach)
}

pub(super) struct ChildSink<'a> {
    pub(super) list: &'a mut Vec<Item>,
    pub(super) owned: &'a mut Vec<OwnedLeaf>,
    pub(super) remaining: usize,
    #[cfg(feature = "window-damage")]
    pub(super) content_offset: Point,
    #[cfg(feature = "window-damage")]
    pub(super) own_reach: Option<&'a mut Option<Reach>>,
}

// Lowers the placed child `node_id` directly into `out` as a parent-owned leaf
// when `out` is `Some` and eligible, otherwise inserts a child record (and
// pushes `Item::child(record)` into `out.list` when `out` is `Some`).
enum ChildLowering {
    Owned,
    Leaf(RecordId),
    Layer(RecordId, DirectOutcome),
}

#[inline]
fn append_owned_leaf(
    store: &mut SceneStore,
    sink: &mut ChildSink<'_>,
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
) {
    let item_start = sink.list.len();
    let (leaf, leaf_reach) = write_owned_leaf_items(
        store,
        (sink.list, &mut OwnDraws::none()),
        node_id,
        data,
        item_start,
    );
    #[cfg(feature = "window-damage")]
    if let Some(Some(parent_own)) = sink.own_reach.as_deref_mut() {
        let origin = leaf.origin();
        let shift_x = origin.x + sink.content_offset.x;
        let shift_y = origin.y + sink.content_offset.y;
        let placed = leaf_reach.mapped(|rect| rect.translate(shift_x, shift_y));
        *parent_own = parent_own.union(placed);
    }
    #[cfg(not(feature = "window-damage"))]
    let _ = leaf_reach;
    if sink.owned.capacity() == 0 {
        *sink.owned = store.lists.take_leaves();
        if sink.remaining > 1 {
            sink.owned.reserve(sink.remaining);
        }
    }
    sink.owned.push(leaf);
}

pub(super) fn lower_child_into(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (parent, ownership): (RecordId, LeafOwnership),
    node_id: NodeId,
    context: LowerContext,
    mut out: Option<ChildSink<'_>>,
) -> Option<Item> {
    let mut children = LowerChildren::Zero;
    let mut child_context = context;
    let mut list = Vec::<Item>::new();
    let outcome = read_placed_node_data(applier, node_id, Level::Child, |data| {
        if lowers_inline(&data) {
            if let Some(sink) = &mut out
                && can_own_inline_in_parent(&data, node_id, ownership)
                && fits_owned_slot(&data, sink.list.len())
            {
                append_owned_leaf(store, sink, node_id, &data);
                return ChildLowering::Owned;
            }
            let record = store.insert(RecordSeed {
                kind: RecordKind::Leaf,
                node: Some(node_id),
                parent: Some(parent),
            });
            write_leaf_child(store, (record, node_id), &data, context);
            return ChildLowering::Leaf(record);
        }
        let record = store.insert(RecordSeed {
            kind: RecordKind::Layer,
            node: Some(node_id),
            parent: Some(parent),
        });
        let mut scratch = DirectScratch {
            children: &mut children,
            child_context: &mut child_context,
            list: &mut list,
        };
        let direct = begin_direct_layer(
            store,
            (node_id, record),
            context,
            RecordFreshness::Fresh,
            &data,
            &mut scratch,
        );
        ChildLowering::Layer(record, direct)
    })?;
    let record = match outcome {
        ChildLowering::Owned => return None,
        ChildLowering::Leaf(record) => record,
        ChildLowering::Layer(record, direct) => {
            complete_direct_layer(
                applier,
                store,
                (node_id, Level::Child, record),
                (context, child_context),
                direct,
                (children, list),
            );
            record
        }
    };
    let item = Item::child(record);
    if let Some(sink) = out {
        sink.list.push(item);
    }
    Some(item)
}

// Outcome of attempting an in-place update of an owned leaf slot.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OwnedLeafUpdate {
    Unchanged,
    Updated,
    ReconcileParent,
}

// Whether a `RecordKind::Leaf` child can now be demoted into its parent's
// owned-leaf span.
pub(super) fn can_demote_leaf(
    applier: &mut MemoryApplier,
    store: &SceneStore,
    record: RecordId,
    node_id: NodeId,
    ownership: LeafOwnership,
) -> bool {
    ownership == LeafOwnership::Allowed
        && store.kind(record) == RecordKind::Leaf
        && read_placed_node_data(applier, node_id, Level::Child, |data| {
            can_own_in_parent(&data, node_id, ownership)
        })
        .unwrap_or(false)
}

// Updates an owned leaf slot in place when it stays simple and keeps its item
// count. Returns `Some(OwnedLeafUpdate::ReconcileParent)` when its parent must
// reconcile a promotion or item-count change, or `None` when the node's data
// is gone. Caller notifies content change on `parent` when `Updated`.
pub(super) fn update_owned_leaf_slot(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (parent, slot, leaf): (RecordId, usize, OwnedLeaf),
    (node_id, kind, ownership): (NodeId, NodeUpdate, LeafOwnership),
) -> Option<OwnedLeafUpdate> {
    read_placed_node_data(applier, node_id, Level::Child, |data| {
        if !can_own_in_parent(&data, node_id, ownership)
            || !fits_owned_slot(&data, leaf.item_start())
        {
            return OwnedLeafUpdate::ReconcileParent;
        }
        let moved = matches!(
            kind,
            NodeUpdate::Moved | NodeUpdate::Layer | NodeUpdate::MovedLayer
        );
        if moved && leaf.size() == data.layout_state.size() {
            let new_origin = data.layout_state.position();
            if leaf.origin() != new_origin {
                store.update_owned_leaf(parent, slot, leaf.with_origin(new_origin));
                return OwnedLeafUpdate::Updated;
            }
            return OwnedLeafUpdate::Unchanged;
        }
        if retext_owned_leaf(store, (parent, slot, leaf), node_id, &data)
            || rewrite_owned_leaf(store, (parent, slot, leaf), node_id, &data)
        {
            OwnedLeafUpdate::Updated
        } else {
            OwnedLeafUpdate::ReconcileParent
        }
    })
}

// Updates an owned leaf in place when it stays simple and keeps its item
// count. Returns `Some(false)` when its parent must reconcile a promotion or
// item-count change, or `None` when the node's data is gone.
pub(super) fn update_dirty_owned_leaf(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (leaf_ref, node_id, kind): (OwnedLeafRef, NodeId, NodeUpdate),
) -> Option<bool> {
    let Some((parent, slot, leaf)) = store.resolve_owned(leaf_ref) else {
        return Some(true);
    };
    let ownership = LeafOwnership::from_layer(store.layer(parent));
    let outcome = update_owned_leaf_slot(
        applier,
        store,
        (parent, slot, leaf),
        (node_id, kind, ownership),
    )?;
    if outcome == OwnedLeafUpdate::Updated {
        store.note_content_change(parent);
    }
    Some(outcome != OwnedLeafUpdate::ReconcileParent)
}

#[inline(never)]
fn try_retext_owned_leaf(
    store: &mut SceneStore,
    parent: RecordId,
    item: Item,
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
    new_start: usize,
) -> Option<OwnedLeaf> {
    let slices = &data.modifier_slices;
    if item.kind() != ItemKind::Text
        || !slices.draw_commands().is_empty()
        || !slices.has_text()
        || new_start > u16::MAX as usize
    {
        return None;
    }
    let origin = data.layout_state.position();
    let size = data.layout_state.size();
    let parts = TextNodeParts::of(node_id, slices, size);
    if !refresh_text_node(store.text_mut(parent, item), &parts) {
        return None;
    }
    let contained = text_contained(store, item, size);
    OwnedLeaf::new(
        node_id,
        origin,
        size,
        new_start,
        1,
        OwnedLeafFlags {
            pixel_sensitive: true,
            contained,
        },
    )
}

#[inline(never)]
fn retext_owned_leaf(
    store: &mut SceneStore,
    (parent, slot, leaf): (RecordId, usize, OwnedLeaf),
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
) -> bool {
    if leaf.item_len() != 1 {
        return false;
    }
    let item = store.items(parent)[leaf.item_start()];
    let Some(updated) =
        try_retext_owned_leaf(store, parent, item, node_id, data, leaf.item_start())
    else {
        return false;
    };
    store.update_owned_leaf(parent, slot, updated);
    true
}

// Updates a kept text owned leaf during a container translate step, writing
// its refreshed text into the existing text item at its new position and size.
pub(super) fn retext_kept_owned_leaf(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (parent, old_item, old_leaf): (RecordId, Item, OwnedLeaf),
    new_start: usize,
) -> Option<OwnedLeaf> {
    if old_item.kind() != ItemKind::Text {
        return None;
    }
    let node_id = old_leaf.node_id();
    read_placed_node_data(applier, node_id, Level::Child, |data| {
        if !can_own_in_parent(&data, node_id, LeafOwnership::Allowed) {
            return None;
        }
        try_retext_owned_leaf(store, parent, old_item, node_id, &data, new_start)
    })
    .flatten()
}

// Moves a kept owned leaf to `new_origin` during a container translate step:
// because owned leaf items live in leaf-local coordinates, both text and shape
// leaves keep their existing items in place without re-recording.
pub(super) fn move_kept_owned_leaf(
    old_items: &[Item],
    old_leaf: OwnedLeaf,
    new_origin: Point,
    list: &mut Vec<Item>,
) -> Option<OwnedLeaf> {
    let new_start = list.len();
    let updated = old_leaf.relocated(new_origin, new_start, old_items.len())?;
    list.extend_from_slice(old_items);
    Some(updated)
}

// Writes what an owned leaf draws now into its items. `false`, with the store
// as it was, when the leaf draws another number of items: the parent still
// names the old ones until it reconciles.
#[inline(never)]
fn rewrite_owned_leaf(
    store: &mut SceneStore,
    (parent, slot, leaf): (RecordId, usize, OwnedLeaf),
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
) -> bool {
    let slices = &data.modifier_slices;
    let backgrounds = slices
        .draw_commands()
        .iter()
        .filter(|command| matches!(command, DrawCommand::Background(_)))
        .count();
    if slices.has_text() {
        return rewrite_owned_text_leaf(store, (parent, slot, leaf), node_id, data, backgrounds);
    }
    if backgrounds != leaf.item_len() {
        return false;
    }
    replace_owned_leaf_items(
        store,
        (parent, slot, leaf),
        node_id,
        data,
        false,
        |_, _, _| None,
    );
    true
}

#[inline(never)]
fn rewrite_owned_text_leaf(
    store: &mut SceneStore,
    (parent, slot, leaf): (RecordId, usize, OwnedLeaf),
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
    backgrounds: usize,
) -> bool {
    let text_parts = TextNodeParts::of(node_id, &data.modifier_slices, data.layout_state.size());
    let text = text_parts.draws_text().then_some(&text_parts);
    if backgrounds + usize::from(text.is_some()) != leaf.item_len() {
        return false;
    }
    replace_owned_leaf_items(
        store,
        (parent, slot, leaf),
        node_id,
        data,
        text.is_some(),
        |store, own, old_text| {
            let parts = text?;
            if let Some(old_text) = old_text {
                if refresh_text_node(store.text_mut(parent, old_text), parts) {
                    return Some(old_text);
                }
                store.remove_item(old_text);
                return None;
            }
            text_item(
                store,
                own,
                (node_id, &data.modifier_slices),
                data.layout_state.size(),
            )
        },
    );
    true
}

#[inline]
fn replace_owned_leaf_items(
    store: &mut SceneStore,
    (parent, slot, leaf): (RecordId, usize, OwnedLeaf),
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
    take_trailing_text: bool,
    make_text_item: impl FnOnce(&mut SceneStore, &mut OwnDraws<'_>, Option<Item>) -> Option<Item>,
) {
    let mut old = store.lists.take();
    match &store.items(parent)[leaf.item_range()] {
        [] => {}
        [only] => old.push(*only),
        [first, second] => {
            old.push(*first);
            old.push(*second);
        }
        rest => old.extend_from_slice(rest),
    }
    let old_text =
        if take_trailing_text && old.last().is_some_and(|item| item.kind() == ItemKind::Text) {
            old.pop()
        } else {
            None
        };
    let mut own = OwnDraws::of(parent, &old, &[]);
    let mut new_items = store.lists.take();
    let (new_leaf, _) = write_owned_leaf_with_text(
        store,
        (&mut new_items, &mut own),
        node_id,
        data,
        leaf.item_start(),
        |store, own| make_text_item(store, own, old_text),
    );
    store.replace_owned_leaf_items_in_place(parent, slot, &new_items, new_leaf);
    own.finish(store);
    store.lists.give(new_items);
    store.lists.give(old);
}
