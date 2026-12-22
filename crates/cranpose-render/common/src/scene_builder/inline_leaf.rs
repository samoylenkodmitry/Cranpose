// Leaf nodes that draw in their parent's layer: which nodes lower so, how
// they lower, and how a scene update brings one to its node's state.

use cranpose_core::{MemoryApplier, NodeId, RecordId, collections::map::HashMap};
use cranpose_ui::{ModifierNodeSlices, Point, Rect, Size};

use super::{
    AbsOrigin, DrawTarget, Level, LowerContext, SnapshotNodeData, assign_layer,
    draw_recording::OwnDraws,
    lend_placed_node_data, modifier_slices_have_origin_sinks,
    node_layer::NodeContent,
    read_placed_node_data, remove_dirty_descendants, slices_hit_something,
    text_node::{TextNodeParts, drawn_text, refresh_text_node},
    translate_layer::holds_hit_geometry,
    with_node_layer, write_node_layer,
};
use crate::{
    NodeUpdate,
    graph::ProjectiveTransform,
    scene_store::{Item, ItemKind, Leaf, RecordFlags, RecordKind, SceneStore},
};

// Whether a node with `slices`, `size` and no children draws in its
// parent's layer: it sets no graphics layer and no clip, chains no draws
// before a layer, handles no pointer, publishes no window geometry, does
// not translate content, and its layer would be its own rect.
fn slices_lower_inline(slices: &ModifierNodeSlices, size: Size, layer_bounds: Rect) -> bool {
    !slices.has_outer_wrapper()
        && !slices.clip_to_bounds()
        && !slices.has_graphics_layer()
        && !slices.translated_content_context()
        && !slices_hit_something(slices)
        && slices.pointer_input_size_sinks().is_empty()
        && !modifier_slices_have_origin_sinks(slices)
        && layer_bounds == Rect::from_size(size)
}

// Whether the child node of `data` draws in its parent's layer.
pub(super) fn lowers_inline(data: &SnapshotNodeData<'_>) -> bool {
    data.children.is_empty()
        && !data.window_root
        && slices_lower_inline(
            &data.modifier_slices,
            data.layout_state.size(),
            data.layer_bounds(),
        )
}

// Writes the placed child `node_id` of `data` into `record`, whose items
// are empty, as a leaf, which takes a layer when its draws group.
pub(super) fn write_leaf_child(
    store: &mut SceneStore,
    (record, node_id): (RecordId, NodeId),
    data: &SnapshotNodeData<'_>,
    context: LowerContext,
) {
    write_inline(store, record, node_id, data, context);
    if !draws_inline(store, record) {
        layer_from_content(store, record, node_id, data, context);
    }
}

// Writes the node `node_id` of `data`, placed under `context`, into
// `record`, whose items are empty, as a leaf.
fn write_inline(
    store: &mut SceneStore,
    record: RecordId,
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
    context: LowerContext,
) {
    let flags = leaf_flags(data, context);
    let mut list = store.lists.take();
    let items = (&mut list, &mut OwnDraws::none());
    write_inline_content(store, (record, node_id), items, data, flags);
    store.write_leaf(record, leaf_of(node_id, data, flags), &list);
    store.lists.give(list);
}

// Writes the draws and text of the node `node_id` of `data`, a leaf with
// `flags`, into `list`, items of `record`.
fn write_inline_content(
    store: &mut SceneStore,
    (record, node_id): (RecordId, NodeId),
    (list, own): (&mut Vec<Item>, &mut OwnDraws<'_>),
    data: &SnapshotNodeData<'_>,
    flags: RecordFlags,
) {
    let draws = DrawTarget {
        size: data.layout_state.size(),
        motion_context_animated: flags.contains(RecordFlags::MOTION_ANIMATED),
        paint: None,
    };
    let content = NodeContent::of(record, node_id, &data.modifier_slices, draws);
    if content.write_behind(store, (list, own)) {
        content.write_over(store, (list, own), 0);
    }
}

// The leaf the node `node_id` of `data` draws as, with `flags`.
fn leaf_of(node_id: NodeId, data: &SnapshotNodeData<'_>, flags: RecordFlags) -> Leaf {
    Leaf {
        node: node_id,
        size: data.layout_state.size(),
        content_offset: data.layout_state.content_offset(),
        origin_in_parent: data.layout_state.position(),
        flags,
    }
}

// Writes the node `node_id` of `data` again into `record`, its leaf, for
// the change `kind`: each draw and the text take the item `record` held in
// their place when that one can hold them, and the items no draw took go. A
// node whose draws now group some of them takes a layer of its own.
fn rewrite_inline(
    store: &mut SceneStore,
    (record, node_id): (RecordId, NodeId),
    kind: NodeUpdate,
    data: &SnapshotNodeData<'_>,
    context: LowerContext,
) {
    let flags = leaf_flags(data, context);
    let mut old = store.lists.take();
    old.extend_from_slice(store.items(record));
    let mut own = OwnDraws::of(record, &old, &[]);
    let mut list = store.lists.take();
    write_inline_content(store, (record, node_id), (&mut list, &mut own), data, flags);
    // A change of draws alone that kept every item leaves the node's
    // layout: the leaf's rows hold.
    if kind == NodeUpdate::Draws && list == old {
        store.note_content_change(record);
    } else {
        store.write_leaf(record, leaf_of(node_id, data, flags), &list);
        own.finish(store);
        if !draws_inline(store, record) {
            layer_from_content(store, record, node_id, data, context);
        }
    }
    store.lists.give(list);
    store.lists.give(old);
}

// Puts `record`, the leaf of the node of `data`, where the node lies under
// `context`.
fn place_inline(
    store: &mut SceneStore,
    record: RecordId,
    data: &SnapshotNodeData<'_>,
    context: LowerContext,
) {
    store.place_leaf(
        record,
        data.layout_state.position(),
        leaf_flags(data, context),
    );
}

// The flags of the leaf of the node of `data` under `context`: whether it
// lies in a motion context and whether it starts one itself.
fn leaf_flags(data: &SnapshotNodeData<'_>, context: LowerContext) -> RecordFlags {
    let own = data.modifier_slices.motion_context_animated();
    let mut flags = RecordFlags::default();
    if own {
        flags = flags.with(RecordFlags::OWN_MOTION_ANIMATED);
    }
    if context.inherited.motion_context_animated || own {
        flags = flags.with(RecordFlags::MOTION_ANIMATED);
    }
    flags
}

// Whether the content just written into `record` draws in its parent's
// layer: a transform or clip in its draws groups some of them into a
// record, which only a layer of the node's own holds.
fn draws_inline(store: &SceneStore, record: RecordId) -> bool {
    store
        .items(record)
        .iter()
        .all(|item| item.kind() != ItemKind::Child)
}

// Makes `record`, which holds the content of the node of `data`, the
// node's layer.
fn layer_from_content(
    store: &mut SceneStore,
    record: RecordId,
    node_id: NodeId,
    data: &SnapshotNodeData<'_>,
    context: LowerContext,
) {
    with_node_layer(
        node_id,
        &data.modifier_slices,
        &data.layout_state,
        Some(data.layer_bounds()),
        context,
        |head, _| assign_layer(store, record, head),
    );
}

// Updates `record`, the leaf of the dirty node `node_id`, for the change
// `kind` under `context`: in place while the node draws inline, else as
// its new layer. A node that draws inline publishes no window geometry, so
// `context` holds none. `window` works out where the records above `record`
// put their children, for the node that takes a layer. Returns whether hit
// geometry changed: only a node that takes a layer with a hit target changes
// it. `None` when the node's data is gone.
pub(super) fn update_dirty_inline(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (record, node_id, kind): (RecordId, NodeId, NodeUpdate),
    context: LowerContext,
    window: impl FnOnce(&SceneStore) -> AbsOrigin,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) -> Option<bool> {
    let inline = read_placed_node_data(applier, node_id, Level::Child, |data| {
        if !lowers_inline(&data) {
            return None;
        }
        // Without a layer the node's layer properties draw nothing: a node
        // that kept its size only moves.
        let moved = matches!(
            kind,
            NodeUpdate::Moved | NodeUpdate::Layer | NodeUpdate::MovedLayer
        );
        if moved && store.layer(record).size() == data.layout_state.size() {
            place_inline(store, record, &data, context);
        } else if !retext_inline(store, record, &data, context) {
            rewrite_inline(store, (record, node_id), kind, &data, context);
        }
        Some(false)
    })?;
    if let Some(changed) = inline {
        return Some(changed);
    }
    lend_placed_node_data(applier, node_id, Level::Child, |data, applier| {
        store.drop_items(record);
        let context = LowerContext {
            parent_abs: Some(window(store)),
            ..context
        };
        write_node_layer(applier, store, node_id, &data, context, record);
        remove_dirty_descendants(store, record, dirty_nodes);
        holds_hit_geometry(store.layer(record))
    })
}

// Writes the text of the node of `data`, a label that drew its text and
// nothing else, into the text `record` drew, placed under `context`: a
// text and style that stay keep their paint. False when either drew more.
fn retext_inline(
    store: &mut SceneStore,
    record: RecordId,
    data: &SnapshotNodeData<'_>,
    context: LowerContext,
) -> bool {
    let slices = &data.modifier_slices;
    if !slices.draw_commands().is_empty() || !slices.has_text() {
        return false;
    }
    let size = data.layout_state.size();
    let Some(node_id) = store.layer(record).owner() else {
        return false;
    };
    let Some(text) = drawn_text(store, record) else {
        return false;
    };
    if !refresh_text_node(
        text,
        &TextNodeParts::with_rect(node_id, slices, data.text_content_rect()),
    ) {
        return false;
    }
    place_inline(store, record, data, context);
    store.write_size(record, size.width, size.height);
    store.note_content_change(record);
    true
}

// Writes the text of `record`, the leaf of a label a translated container
// keeps for a content change, where it now lies under `context`. False
// when it no longer draws its text alone inline, which leaves it to the
// walk beneath the container.
pub(super) fn retext_kept_inline(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    record: RecordId,
    context: LowerContext,
) -> bool {
    let Some(node_id) = store.layer(record).owner() else {
        return false;
    };
    read_placed_node_data(applier, node_id, Level::Child, |data| {
        lowers_inline(&data) && retext_inline(store, record, &data, context)
    })
    .unwrap_or(false)
}

// Turns `record`, the layer of a dirty node a scene update kept, into the
// leaf drawn in its parent's layer, placed in a parent whose content is
// offset by `parent_content_offset`, once the node lowers inline, as a fresh
// build lowers it: a leaf whose graphics layer, clip or pointer handling
// went away. Returns `true` when the folded leaf can also be owned directly by
// its parent record. Every other layer keeps its layer after a check of its own
// fields, inline here: most kept layers have properties or children.
#[inline]
pub(super) fn fold_kept_leaf(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    record: RecordId,
    parent_content_offset: Point,
) -> bool {
    let layer = store.layer(record);
    if layer.kind() == RecordKind::Layer
        && layer.props().is_none()
        && layer.node_id().is_some()
        && !layer.clip_to_bounds()
        && !layer.translated_content_context()
        && !layer.has_owned_leaves()
        && layer.children().next().is_none()
        && !layer.has_origin_sinks()
    {
        fold_leaf_layer(applier, store, record, parent_content_offset)
    } else {
        false
    }
}

// Turns `record`, a leaf's layer without properties, into the leaf drawn in
// its parent's layer when its node lowers inline. A leaf's own draws
// without a group draw alike in either record, so the content stays as it
// is. Returns `true` when the leaf can also be owned directly by its parent.
#[inline(never)]
fn fold_leaf_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    record: RecordId,
    parent_content_offset: Point,
) -> bool {
    let layer = store.layer(record);
    let Some(node_id) = layer.node_id() else {
        return false;
    };
    let parent_allows_owned = store.parent(record).is_some_and(|parent| {
        let parent_layer = store.layer(parent);
        parent_layer.kind() == RecordKind::Layer
            && super::owned_leaf::LeafOwnership::from_layer(parent_layer)
                == super::owned_leaf::LeafOwnership::Allowed
    });
    let Some(demote) = read_placed_node_data(applier, node_id, Level::Child, |data| {
        if !lowers_inline(&data) {
            return None;
        }
        let demote = parent_allows_owned
            && super::owned_leaf::can_own_in_parent(
                &data,
                node_id,
                super::owned_leaf::LeafOwnership::Allowed,
            );
        Some(demote)
    })
    .flatten() else {
        return false;
    };
    let layer = store.layer(record);
    let origin = layer.origin_in_parent();
    let motion = layer
        .flags()
        .only(RecordFlags::MOTION_ANIMATED | RecordFlags::OWN_MOTION_ANIMATED);
    store.set_kind(record, RecordKind::Leaf, Some(node_id));
    store.set_placement(
        record,
        origin,
        Some(ProjectiveTransform::translation(
            origin.x + parent_content_offset.x,
            origin.y + parent_content_offset.y,
        )),
    );
    store.write_flags(record, motion);
    store.note_content_change(record);
    demote
}
