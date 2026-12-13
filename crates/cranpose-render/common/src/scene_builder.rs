use std::{any::Any, rc::Rc};

use cranpose_core::{
    MemoryApplier, NodeId, RecordId,
    collections::{growth_slack::GrowthSlack, map::HashMap},
};
use cranpose_ui::{ModifierNodeSlices, ModifierSlicesRef, Point, Rect, SubcomposeLayoutNode};

use crate::{
    NodeUpdate, SceneUpdates,
    graph::ProjectiveTransform,
    layer_transform::layer_transform_to_parent,
    scene_store::{
        HeadKind, Item, LayerHead, LayerRef, MotionState, OwnDrawsStamp, RecordFlags, RecordKind,
        SceneStore,
    },
};

mod dirty_records;
use dirty_records::{DirtyPlace, update_dirty_records};
mod draw_recording;
#[cfg(feature = "layer-tree")]
pub(crate) use draw_recording::draw_command_items;
use draw_recording::{
    DrawPass, DrawTarget, GroupPaint, NodeCommands, NodeDraws, OwnDraws, append_draw_nodes,
    draw_nodes, layer_node_capacity, text_item,
};
mod graph_changes;
use graph_changes::GraphChanges;
mod hit_graph;
pub(crate) use hit_graph::HitGraphState;
use hit_graph::rebuild_tracking_hits;
mod inline_leaf;
use inline_leaf::{lower_child, update_dirty_inline};
mod layer_shape;
use layer_shape::{shaped_graphics_layer, shaped_outer_graphics_layer};
mod text_node;
mod translate_geometry;
use text_node::translate_unwrapped;
use translate_geometry::{KeptChild, TranslateGeometry, move_kept_child, translate_retained_child};
mod node_data;
use node_data::{
    PlacedGeometry, SharedRead, lend_node_data, lend_placed_node_data, placed_child_geometry,
    read_current_shared, read_node_data, read_node_shared, read_placed_node_data, read_placed_shared,
};
mod node_layer;
use node_layer::{
    AbsOrigin, LowerContext, WrapperLevel, WrapperPlacement, assign_layer, assign_wrapper_head,
    clear_wrapper_draws, hit_test_from_slices, layer_and_node_bounds, layer_identity,
    lower_root_into, modifier_slices_have_origin_sinks, placing_transform, set_bounds,
    slices_hit_something, with_node_layer, wrapper_bounds, wrapper_levels, write_node_content,
    write_node_layer, write_wrapper_chain,
};
mod parent_origin;
use parent_origin::ParentOrigin;
mod translate_layer;
pub(crate) use translate_layer::TranslateScratch;
use translate_layer::{
    ItemParts, TranslatedContainer, translate_tracking_hits, translated_container,
    write_own_content_around_children,
};

#[derive(Clone, Copy)]
struct SlicesView<'a> {
    slices: &'a ModifierNodeSlices,
    shared: Option<&'a Rc<ModifierNodeSlices>>,
}

impl<'a> SlicesView<'a> {
    #[inline]
    fn of(slices: &'a ModifierSlicesRef<'_>) -> Self {
        Self {
            slices,
            shared: slices.shared(),
        }
    }

    #[inline]
    fn shared(&self) -> Option<&'a Rc<ModifierNodeSlices>> {
        self.shared
    }
}

impl std::ops::Deref for SlicesView<'_> {
    type Target = ModifierNodeSlices;

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.slices
    }
}

struct SnapshotNodeData<'a> {
    layout_state: cranpose_ui::widgets::LayoutState,
    modifier_slices: SlicesView<'a>,
    children: &'a [NodeId],
    window_root: bool,
}

/// Why a scoped scene update could not be applied, forcing the caller to throw
/// the scene away and build it again from the applier.
///
/// The reason has to travel with the outcome because the shell picks the
/// scoped path from the shape of the dirty set, before this code runs, and
/// logs that choice. A frame that chose the scoped path and then rebuilt the
/// whole scene is the expensive case, and in the log it reads exactly like a
/// cheap patch -- so the fallback says so itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphRebuildReason {
    /// The root was dirty and its replacement layer could not be built.
    RootLayerUnavailable,
    /// A dirty subtree's replacement layer could not be built.
    DirtyLayerUnavailable,
    /// This many dirty nodes own no record in the scene, so the scoped walk
    /// never reached them. A dirty node that never made a record, or whose
    /// record left the scene this frame, cannot be patched in place.
    UnmatchedDirtyNodes(usize),
}

/// The outcome of a scoped scene update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphUpdate {
    /// The dirty nodes were updated in place.
    Patched,
    /// The update could not be applied and the graph must be built again, for the given reason.
    NeedsRebuild(GraphRebuildReason),
}

/// The outcome of a scoped update together with its effect on hit testing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphUpdateReport {
    /// Whether the graph was patched or must be rebuilt.
    pub update: GraphUpdate,
    /// Whether the update changed hit geometry or handlers, so the hit targets must be collected
    /// again.
    pub hit_graph_dirty: bool,
    /// Whether the update moved a layer in its parent by the layer's own properties, as an
    /// animated graphics layer or offset moves it, which no layout pass reports.
    pub layers_moved: bool,
}

impl GraphUpdateReport {
    fn patched(changes: GraphChanges) -> Self {
        Self {
            update: GraphUpdate::Patched,
            hit_graph_dirty: changes.contains(GraphChanges::Hits),
            layers_moved: changes.contains(GraphChanges::Moves),
        }
    }

    fn needs_rebuild(reason: GraphRebuildReason) -> Self {
        Self {
            update: GraphUpdate::NeedsRebuild(reason),
            hit_graph_dirty: true,
            layers_moved: true,
        }
    }

    /// Whether the graph was patched in place.
    pub fn applied(self) -> bool {
        matches!(self.update, GraphUpdate::Patched)
    }

    /// Why the graph must be rebuilt, or `None` when it was patched.
    pub fn rebuild_reason(self) -> Option<GraphRebuildReason> {
        match self.update {
            GraphUpdate::Patched => None,
            GraphUpdate::NeedsRebuild(reason) => Some(reason),
        }
    }
}

// The room an update keeps its dirty nodes in, which the next update on the
// thread takes again.
#[derive(Default)]
pub(crate) struct DirtyRoom {
    nodes: HashMap<NodeId, NodeUpdate>,
    order: Vec<DirtyPlace>,
    ancestors: Vec<NodeId>,
}

impl DirtyRoom {
    // Gives back the room a burst of dirty nodes took.
    fn trim(&mut self) {
        self.nodes.trim_growth_slack();
        self.order.trim_growth_slack();
        self.ancestors.trim_growth_slack();
    }
}

// Gives back the room the updates of the thread took for their dirty nodes.
pub(crate) fn trim_dirty_room() {
    crate::thread_state::with(|state| {
        if let Some(mut room) = state.dirty_node_scratch.take() {
            room.trim();
            state.dirty_node_scratch.set(Some(room));
        }
    });
}

/// Builds the records of the layout tree below `root`, read from `applier`.
/// Returns `None` when `root` cannot be lowered to a layer.
pub fn build_from_applier(applier: &mut MemoryApplier, root: NodeId) -> Option<SceneStore> {
    let mut store = SceneStore::new();
    rebuild_from_applier(applier, root, &mut store).then_some(store)
}

// Lowers the layout tree below `root` into `store` again, its records reusing
// the store's rows and arenas. Returns `false` and leaves the store empty
// when `root` cannot be lowered to a layer.
pub(crate) fn rebuild_from_applier(
    applier: &mut MemoryApplier,
    root: NodeId,
    store: &mut SceneStore,
) -> bool {
    store.begin_update();
    if let Some(record) = store.root() {
        release_for_rebuild(store, record);
    }
    store.window_followers.clear();
    if !lower_root_into(applier, store, root) {
        store.clear();
        return false;
    }
    if let Some(record) = store.root() {
        store.note_content_change(record);
    }
    store.finish_update();
    true
}

// Applies `updates` to `store` in place, and reports whether the hit targets
// must be collected again or why the store must be built again.
pub(crate) fn update_from_applier(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    updates: SceneUpdates<'_>,
) -> GraphUpdateReport {
    let report = update_from_applier_inner(applier, store, updates);
    if !updates.is_empty() && report.applied() {
        store.finish_update();
    }
    report
}

// Returns a move when a node's layer change merged into new content: its
// layer is lowered again, which keeps no record of where it lay.
fn dirty_node_updates(
    updates: SceneUpdates<'_>,
    dirty: &mut HashMap<NodeId, NodeUpdate>,
) -> GraphChanges {
    dirty.clear();
    dirty.reserve(updates.len());
    let mut changes = GraphChanges::default();
    for &(id, update) in updates {
        dirty
            .entry(id)
            .and_modify(|kind| {
                let merged = kind.merge(update);
                if merged == NodeUpdate::Content && (changes_layer(*kind) || changes_layer(update))
                {
                    changes = GraphChanges::Moves;
                }
                *kind = merged;
            })
            .or_insert(update);
    }
    changes
}

fn changes_layer(update: NodeUpdate) -> bool {
    matches!(update, NodeUpdate::Layer | NodeUpdate::MovedLayer)
}

fn update_from_applier_inner(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    updates: SceneUpdates<'_>,
) -> GraphUpdateReport {
    if updates.is_empty() {
        return GraphUpdateReport::patched(GraphChanges::default());
    }
    store.begin_update();

    // The room of the frame before keeps its storage for this one.
    let mut room =
        crate::thread_state::with(|state| state.dirty_node_scratch.take()).unwrap_or_default();
    let merged = dirty_node_updates(updates, &mut room.nodes);
    let mut report = update_dirty_nodes(applier, store, &mut room);
    report.layers_moved |= merged.contains(GraphChanges::Moves);
    room.nodes.clear();
    crate::thread_state::with(|state| state.dirty_node_scratch.set(Some(room)));
    report
}

fn update_dirty_nodes(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    room: &mut DirtyRoom,
) -> GraphUpdateReport {
    let DirtyRoom {
        nodes,
        order,
        ancestors,
        ..
    } = room;
    let mut changes = match update_named_nodes(applier, store, nodes, order) {
        Ok(changes) => changes,
        Err(reason) => return GraphUpdateReport::needs_rebuild(reason),
    };
    // A node the store holds no record of, as one placed again, lowers with
    // the nearest node above it that the store draws.
    if !nodes.is_empty() {
        name_drawn_ancestors(applier, store, nodes, ancestors);
    }
    if !nodes.is_empty() {
        changes |= match update_named_nodes(applier, store, nodes, order) {
            Ok(changes) => changes,
            Err(reason) => return GraphUpdateReport::needs_rebuild(reason),
        };
        nodes.retain(|&node, _| is_drawn(applier, node));
    }
    if !nodes.is_empty() {
        return GraphUpdateReport::needs_rebuild(GraphRebuildReason::UnmatchedDirtyNodes(
            nodes.len(),
        ));
    }
    if !store.window_followers.is_empty() {
        changes |= match update_window_followers(applier, store, nodes, order) {
            Ok(changes) => changes,
            Err(reason) => return GraphUpdateReport::needs_rebuild(reason),
        };
    }
    GraphUpdateReport::patched(changes)
}

// Reads again the layers of the nodes that follow where other nodes are in
// the window, now that the update published every window geometry. A node
// no longer drawn, or no longer following, leaves the followers. Out of
// line: few frames show such a node.
#[inline(never)]
fn update_window_followers(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    nodes: &mut HashMap<NodeId, NodeUpdate>,
    order: &mut Vec<DirtyPlace>,
) -> Result<GraphChanges, GraphRebuildReason> {
    let mut followers = std::mem::take(&mut store.window_followers);
    followers.each_kept(
        |node| {
            store.record_of(node).is_some()
                && read_node_data(applier, node, |data| data.modifier_slices.follows_window())
                    .unwrap_or(false)
        },
        |node| {
            nodes.insert(node, NodeUpdate::Layer);
        },
    );
    store.window_followers = followers;
    update_named_nodes(applier, store, nodes, order)
}

// Updates the root and the records of the nodes in `nodes`, taking each node
// it updates out of `nodes`.
fn update_named_nodes(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    nodes: &mut HashMap<NodeId, NodeUpdate>,
    order: &mut Vec<DirtyPlace>,
) -> Result<GraphChanges, GraphRebuildReason> {
    let root = store
        .root()
        .ok_or(GraphRebuildReason::RootLayerUnavailable)?;
    let mut changes = GraphChanges::default();
    if let Some(root_id) = layer_identity(store.layer(root))
        && let Some(kind) = nodes.remove(&root_id)
    {
        changes = update_dirty_root(applier, store, nodes, (root, root_id, kind))?;
        if nodes.is_empty() {
            return Ok(changes);
        }
    }
    let records = update_dirty_records(applier, store, nodes, order)
        .ok_or(GraphRebuildReason::DirtyLayerUnavailable)?;
    Ok(changes | records)
}

// Updates the root, `kind` its update: a retained root layer takes it in
// place, any other root is lowered again with every node beneath it, which
// leaves no node in `nodes`. Out of line: most frames leave the root alone.
#[inline(never)]
fn update_dirty_root(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    nodes: &mut HashMap<NodeId, NodeUpdate>,
    (root, root_id, kind): (RecordId, NodeId, NodeUpdate),
) -> Result<GraphChanges, GraphRebuildReason> {
    let ancestors = TranslateAncestorContext {
        inherited: Inherited::default(),
        parent_abs: ParentOrigin::Known(&AbsOrigin::ROOT),
    };
    if kind == NodeUpdate::Draws
        && redraw_retained_layer(applier, store, root, Level::Root, ancestors.inherited)
    {
        return Ok(GraphChanges::default());
    }
    if let Some(changes) =
        try_update_retained_layer(applier, store, root, nodes, kind, Level::Root, ancestors)
    {
        return Ok(changes);
    }
    let hit_graph_dirty = rebuild_tracking_hits(store, root, |store, root| {
        release_for_rebuild(store, root);
        lower_root_into(applier, store, root_id)
    })
    .ok_or(GraphRebuildReason::RootLayerUnavailable)?;
    store.note_content_change(root);
    nodes.clear();
    Ok(GraphChanges::hits(hit_graph_dirty))
}

// Names in place of each node in `nodes` that the store holds no record of
// the nearest node above it that the store draws, with new content, and
// drops those a subcompose node above keeps inactive, which draw nothing.
// `ancestors` is room for the nodes named.
fn name_drawn_ancestors(
    applier: &mut MemoryApplier,
    store: &SceneStore,
    nodes: &mut HashMap<NodeId, NodeUpdate>,
    ancestors: &mut Vec<NodeId>,
) {
    ancestors.clear();
    nodes.retain(|&node, _| {
        if store.record_of(node).is_some() {
            return true;
        }
        match climb(applier, node, |above| store.record_of(above).is_some()) {
            ClimbEnd::Stop(ancestor) => {
                ancestors.push(ancestor);
                false
            }
            ClimbEnd::Inactive => false,
            ClimbEnd::Top => true,
        }
    });
    for &ancestor in ancestors.iter() {
        nodes
            .entry(ancestor)
            .and_modify(|kind| *kind = kind.merge(NodeUpdate::Content))
            .or_insert(NodeUpdate::Content);
    }
}

fn is_drawn(applier: &MemoryApplier, node: NodeId) -> bool {
    !matches!(climb(applier, node, |_| false), ClimbEnd::Inactive)
}

// Where a climb from a node through the nodes above it ended.
enum ClimbEnd {
    // At the node the climb's `stop` picked.
    Stop(NodeId),
    // Under a subcompose node that keeps the node the climb came from among
    // its inactive children.
    Inactive,
    // Past the top.
    Top,
}

// Climbs from `node` through the nodes above it that are not virtual, up to
// the first that `stop` picks.
fn climb(applier: &MemoryApplier, node: NodeId, stop: impl Fn(NodeId) -> bool) -> ClimbEnd {
    let mut child = node;
    let mut current = node;
    while let Some(parent) = applier
        .get_ref(current)
        .ok()
        .and_then(cranpose_core::Node::parent)
    {
        let Ok(parent_node) = applier.get_ref(parent) else {
            return ClimbEnd::Top;
        };
        current = parent;
        if parent_node.is_virtual() {
            continue;
        }
        let parent_node: &dyn Any = parent_node;
        if let Some(subcompose) = parent_node.downcast_ref::<SubcomposeLayoutNode>()
            && !subcompose.with_active_children(|children| children.contains(&child))
        {
            return ClimbEnd::Inactive;
        }
        if stop(parent) {
            return ClimbEnd::Stop(parent);
        }
        child = parent;
    }
    ClimbEnd::Top
}

// What the records above a layer pass to it, besides where they lie.
#[derive(Clone, Copy, Default)]
struct Inherited {
    motion_context_animated: bool,
    translated_content_context: bool,
    parent_content_offset: Point,
}

#[derive(Clone, Copy)]
struct TranslateAncestorContext<'a> {
    inherited: Inherited,
    parent_abs: ParentOrigin<'a>,
}

// Whether a node lowers as the graph's root, the one node that may be a
// window root, which then draws at the origin.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Root,
    Child,
}

// Whether a retained layer's node kept its place in its parent.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Kept,
    Moved,
}

// Whether a node's layer lies in the wrapper that holds the draws chained
// before its graphics layer.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wrapping {
    Wrapped,
    Bare,
}

fn try_update_retained_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    layer: RecordId,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    kind: NodeUpdate,
    level: Level,
    ancestors: TranslateAncestorContext<'_>,
) -> Option<GraphChanges> {
    match kind {
        NodeUpdate::Moved if level == Level::Child => {
            move_retained_layer(applier, store, layer, ancestors)
                .or_else(|| translate_tracking_hits(applier, store, layer, dirty_nodes, ancestors))
        }
        // A translate keeps the layer's graphics layer: one that changed is
        // lowered again. A draws update that `redraw_retained_layer` could
        // not take comes here.
        NodeUpdate::Content | NodeUpdate::Draws | NodeUpdate::Moved => {
            translate_tracking_hits(applier, store, layer, dirty_nodes, ancestors)
        }
        NodeUpdate::Layer => {
            update_layer_properties(applier, store, layer, level, Position::Kept, ancestors)
        }
        NodeUpdate::MovedLayer => {
            update_layer_properties(applier, store, layer, level, Position::Moved, ancestors)
        }
    }
}

// Records the draws of the node of `container` again around the children its
// layer keeps. False, with nothing written, when the node changed in more than
// its draws. It reads no window geometry above the layer.
fn redraw_retained_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    container: RecordId,
    level: Level,
    inherited: Inherited,
) -> bool {
    let layer = store.layer(container);
    // The wrapper of a node's outer draws is written with its layer.
    if layer.kind() == RecordKind::Wrapper {
        return false;
    }
    let Some(node_id) = layer.node_id() else {
        return false;
    };
    read_placed_node_data(applier, node_id, level, |data| {
        let layer = store.layer(container);
        let placement = layer.origin_in_parent();
        let kept = Position::Kept;
        if !retained_layer_matches_layout(layer, &data, placement, Wrapping::Bare, kept) {
            return false;
        }
        if translated_container(
            store,
            container,
            &data.layout_state,
            &data.modifier_slices,
            inherited,
            Wrapping::Bare,
        )
        .is_none()
        {
            return false;
        }
        let before_own = OwnDrawsStamp::of(store.layer(container));
        let parts = ItemParts::of(store, container);
        let mut list = store.lists.take();
        list.extend_from_slice(parts.children());
        let mut own = parts.own_draws();
        write_own_content_around_children(
            store,
            container,
            (&mut list, &mut own),
            &data.modifier_slices,
            data.layout_state.size(),
        );
        store.replace_redrawn_items(container, &list);
        own.finish(store);
        store.lists.give(list);
        parts.give_back(store);
        if before_own.changed(store.layer(container)) {
            store.note_content_change(container);
        }
        true
    })
    .unwrap_or(false)
}

fn move_retained_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    layer: RecordId,
    ancestors: TranslateAncestorContext<'_>,
) -> Option<GraphChanges> {
    let placed = placed_child_geometry(applier, layer_identity(store.layer(layer))?)?;
    if Rect::from_size(placed.size) != store.layer(layer).node_rect() {
        return None;
    }
    let previous = HitGraphState::of(store.layer(layer));
    translate_retained_child(
        store,
        layer,
        placed.position,
        ancestors.inherited.parent_content_offset,
    );
    let moved = store.layer(layer);
    if moved.has_origin_sinks()
        && let Some(parent_abs) = ancestors.parent_abs.resolve(store)
    {
        publish_retained_window_geometry(applier, moved, parent_abs);
    }
    Some(previous.changes_against(&HitGraphState::of(moved)))
}

fn collect_wrapper_chain(
    store: &SceneStore,
    container: RecordId,
    node_id: NodeId,
) -> Option<(smallvec::SmallVec<[RecordId; 4]>, RecordId)> {
    let mut wrappers = smallvec::SmallVec::new();
    let mut current = container;
    loop {
        let layer = store.layer(current);
        if layer.kind() == RecordKind::Layer && layer.node_id() == Some(node_id) {
            return Some((wrappers, current));
        }
        if layer.kind() != RecordKind::Wrapper || layer.wraps() != Some(node_id) {
            return None;
        }
        wrappers.push(current);
        current = layer
            .children()
            .find(|child| {
                (child.kind() == RecordKind::Layer && child.node_id() == Some(node_id))
                    || (child.kind() == RecordKind::Wrapper && child.wraps() == Some(node_id))
            })?
            .id();
    }
}

fn retained_layer_matches_layout(
    layer: LayerRef<'_>,
    data: &SnapshotNodeData<'_>,
    placement: Point,
    wrapping: Wrapping,
    position: Position,
) -> bool {
    let state = &data.layout_state;
    let slices = &data.modifier_slices;
    (position == Position::Moved || state.position() == placement)
        && Rect::from_size(state.size()) == layer.node_rect()
        && slices.layer_bounds(state.size()) == layer.local_bounds()
        && state.content_offset() == layer.content_offset()
        && slices.has_outer_wrapper() == (wrapping == Wrapping::Wrapped)
}

fn retained_wrapper_matches_layout(
    wrapper: LayerRef<'_>,
    level: &WrapperLevel<'_>,
    size: cranpose_ui::Size,
) -> bool {
    let (local_bounds, _) = wrapper_bounds(level, size);
    let clip_to_bounds = level.outer.is_some_and(|outer| outer.clip_to_bounds());
    Rect::from_size(size) == wrapper.node_rect()
        && local_bounds == wrapper.local_bounds()
        && clip_to_bounds == wrapper.clip_to_bounds()
}

fn wrappers_match_layout(
    store: &SceneStore,
    wrappers: &[RecordId],
    levels: &[WrapperLevel<'_>],
    size: cranpose_ui::Size,
) -> bool {
    wrappers.len() == levels.len()
        && wrappers.iter().zip(levels.iter()).all(|(&wrapper, level)| {
            retained_wrapper_matches_layout(store.layer(wrapper), level, size)
        })
}

fn update_wrapper_chain_properties(
    store: &mut SceneStore,
    wrappers: &[RecordId],
    target: RecordId,
    levels: &[WrapperLevel<'_>],
    outer_place: WrapperPlacement,
) -> GraphChanges {
    let mut changes = GraphChanges::default();
    for index in (0..wrappers.len()).rev() {
        let wrapper = wrappers[index];
        let prev_wrapper = HitGraphState::of(store.layer(wrapper));
        let place = if index == 0 {
            outer_place
        } else {
            WrapperPlacement::INNER
        };
        assign_wrapper_head(store, wrapper, target, &levels[index], place);
        changes |= prev_wrapper.changes_against(&HitGraphState::of(store.layer(wrapper)));
        store.note_property_change(wrapper);
    }
    changes
}

fn update_layer_properties(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    container: RecordId,
    level: Level,
    position: Position,
    ancestors: TranslateAncestorContext<'_>,
) -> Option<GraphChanges> {
    let layer = store.layer(container);
    let node_id = layer_identity(layer)?;
    let wrapping = if layer.kind() == RecordKind::Wrapper {
        Wrapping::Wrapped
    } else {
        Wrapping::Bare
    };
    let wrapped = wrapping == Wrapping::Wrapped;
    // The wrapper of a node's outer draws holds its placement; a moved
    // wrapped node is drawn again.
    if position == Position::Moved && wrapped {
        return None;
    }
    let placement = layer.origin_in_parent();
    let (changes, publish) = read_placed_node_data(applier, node_id, level, |data| {
        let (wrappers, target) = collect_wrapper_chain(store, container, node_id)?;
        let slices = &data.modifier_slices;
        let state = &data.layout_state;
        let levels = wrapper_levels(node_id, slices);
        if !retained_layer_matches_layout(store.layer(target), &data, placement, wrapping, position)
            || !wrappers_match_layout(store, &wrappers, &levels, state.size())
        {
            return None;
        }
        // The node's slices may be new in this update: they and the store's
        // note of the sinks beneath the layer say whether a node reads where
        // the layer lies.
        let reads =
            modifier_slices_have_origin_sinks(slices) || store.layer(target).has_origin_sinks();
        let context = LowerContext {
            inherited: ancestors.inherited,
            parent_abs: if reads {
                ancestors.parent_abs.resolve(store).copied()
            } else {
                None
            },
        };
        let previous = HitGraphState::of(store.layer(target));
        let previous_motion = store.layer(target).motion_context_animated();
        let child_context = with_node_layer(node_id, slices, state, context, |head, children| {
            assign_layer(store, target, head);
            children
        });
        if child_context.inherited.motion_context_animated != previous_motion {
            let next_motion = if child_context.inherited.motion_context_animated {
                MotionState::Animated
            } else {
                MotionState::Settled
            };
            store.propagate_inherited_motion(target, next_motion);
        }
        if wrapped {
            let layer = store.layer(target);
            let transform = layer_transform_to_parent(
                layer.local_bounds(),
                Point::default(),
                layer.graphics_layer(),
            );
            store.set_placement(target, Point::default(), Some(transform));
        }
        let mut changes = previous.changes_against(&HitGraphState::of(store.layer(target)));
        if wrapped {
            let outer_place = WrapperPlacement {
                placement,
                parent_content_offset: ancestors.inherited.parent_content_offset,
            };
            changes |=
                update_wrapper_chain_properties(store, &wrappers, target, &levels, outer_place);
        }
        let publish = store
            .layer(target)
            .has_origin_sinks()
            .then_some(child_context.parent_abs)
            .flatten()
            .map(|child_abs| (target, child_abs));
        Some((changes, publish))
    })??;
    if let Some((target, child_abs)) = publish {
        publish_children_window_geometry(applier, store.layer(target), &child_abs);
    }
    Some(changes)
}

fn publish_children_window_geometry(
    applier: &mut MemoryApplier,
    layer: LayerRef<'_>,
    child_abs: &AbsOrigin,
) {
    for child in layer.children() {
        publish_retained_window_geometry(applier, child, child_abs);
    }
}

pub(crate) fn publish_space(applier: &mut MemoryApplier, store: &SceneStore) {
    if !crate::thread_state::with(|state| state.space_changed.replace(false)) {
        return;
    }
    publish_space_now(applier, store);
}

#[cold]
#[inline(never)]
fn publish_space_now(applier: &mut MemoryApplier, store: &SceneStore) {
    let Some(root_layer) = store.root_layer() else {
        return;
    };
    let root = ProjectiveTransform::identity();
    crate::space::for_each_window_scene(root_layer, root, &mut |scene_layer, to_window| {
        let Some(scene) = crate::space::scene_of(scene_layer) else {
            return;
        };
        if scene.eye.is_none() && !scene_layer.has_origin_sinks() {
            return;
        }
        let Some(tree) = crate::space::SpaceTree::of(scene_layer) else {
            return;
        };
        let rect = scene_layer.local_bounds();
        let view = crate::space::EyeView::of(&tree, rect.size());
        if let Some(eye) = &scene.eye {
            eye.world.rebuild(|world| view.build_world(&tree, world));
        }
        if !scene_layer.has_origin_sinks() {
            return;
        }
        let to_window = ProjectiveTransform::translation(rect.x, rect.y).then(to_window);
        // The owner of a layer drawn on several meshes places it.
        for seen in view
            .surfaces
            .iter()
            .filter(|seen| seen.mesh == 0 && seen.layer.has_origin_sinks())
        {
            if let Some(content) = view.content_to_window(seen, to_window) {
                publish_content_geometry(applier, seen.layer, content);
            }
        }
    });
}

fn publish_content_geometry(
    applier: &mut MemoryApplier,
    layer: LayerRef<'_>,
    to_window: ProjectiveTransform,
) {
    if layer.flags().contains(RecordFlags::ORIGIN_SINKS)
        && let Some(node_id) = layer.node_id()
    {
        read_node_data(applier, node_id, |data| {
            data.modifier_slices.publish_window_geometry(
                Point::default(),
                Some(to_window),
                data.layout_state.size(),
            );
        });
    }
    for child in layer.children() {
        if child.has_origin_sinks() && child.graphics_layer().space.is_none() {
            publish_content_geometry(applier, child, child.transform_to_parent().then(to_window));
        }
    }
}

fn publish_retained_window_geometry(
    applier: &MemoryApplier,
    layer: LayerRef<'_>,
    parent_abs: &AbsOrigin,
) {
    if !layer.has_origin_sinks() {
        return;
    }
    let child_abs = parent_abs.children_of(layer);
    if layer.flags().contains(RecordFlags::ORIGIN_SINKS)
        && let Some(node_id) = layer.node_id()
    {
        let origin = layer.origin_in_parent();
        read_node_shared(applier, node_id, |data| {
            data.modifier_slices.publish_window_geometry(
                Point {
                    x: parent_abs.content_origin.x + origin.x,
                    y: parent_abs.content_origin.y + origin.y,
                },
                child_abs.window_transform,
                data.layout_state.size(),
            );
        });
    }
    for child in layer.children() {
        publish_retained_window_geometry(applier, child, &child_abs);
    }
}

#[cold]
#[inline(never)]
fn note_space_change() {
    crate::thread_state::with(|state| state.space_changed.set(true));
}

fn release_for_rebuild(store: &mut SceneStore, record: RecordId) {
    store.drop_items(record);
    store.set_hit_test(record, None);
}

fn forget_dirty_subtree(
    store: &SceneStore,
    record: RecordId,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) {
    if let Some(node_id) = layer_identity(store.layer(record)) {
        dirty_nodes.remove(&node_id);
    }
    remove_dirty_descendants(store, record, dirty_nodes);
}

// Takes the node of `item`, an item of a record, and every node beneath it
// out of `dirty_nodes`.
fn forget_dirty_node(
    store: &SceneStore,
    item: Item,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) {
    if let Some(record) = item.as_child() {
        forget_dirty_subtree(store, record, dirty_nodes);
    }
}

fn remove_dirty_descendants(
    store: &SceneStore,
    record: RecordId,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) {
    for child in store.layer(record).children() {
        if let Some(node_id) = child.node_id() {
            dirty_nodes.remove(&node_id);
        }
        remove_dirty_descendants(store, child.id(), dirty_nodes);
    }
}

// The node an item of a record draws: a child record's, `None` for the
// record's own draws and draw groups.
#[inline]
fn child_identity(store: &SceneStore, item: Item) -> Option<NodeId> {
    item.as_child()
        .and_then(|child| layer_identity(store.layer(child)))
}

#[cfg(test)]
#[path = "tests/scene_builder_tests.rs"]
mod tests;
