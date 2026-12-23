// How a scene update brings a retained layer to its node's new layout in
// place: the layer keeps the child records that stay, moves them, and
// builds only the children that enter.

use std::ops::{Range, RangeInclusive};

use cranpose_core::{MemoryApplier, NodeId, RecordId, collections::map::HashMap};
use cranpose_ui::{LayoutNode, ModifierNodeSlices, Point, Rect, Size, widgets::LayoutState};

use super::{
    DrawTarget, GraphChanges, GroupPaint, Inherited, KeptChild, OwnDraws, ParentOrigin,
    PlacedGeometry, SnapshotNodeData, TranslateAncestorContext, TranslateGeometry,
    WrapperPlacement, Wrapping, clear_wrapper_draws, collect_wrapper_chain, hit_test_from_slices,
    layer_and_node_bounds, layer_identity, modifier_slices_have_origin_sinks,
    owned_leaf::LeafOwnership,
    placed_geometry_in, placing_transform, read_node_data, read_node_data_with_applier,
    retained_wrapper_matches_layout, set_bounds, shaped_graphics_layer,
    shaped_outer_graphics_layer,
    text_node::{draws_text_alone, translate_leaf_text},
    translate_owned::{
        PreparedMixedBranch, ReconciledMixedBranch, finish_kept_in_order, finish_mixed_branch,
        prepare_mixed_branch, reconcile_mixed_branch,
    },
    wrapper_bounds, wrapper_levels, write_node_content, write_wrapper_chain,
};
use crate::{
    NodeUpdate,
    graph::{HitTestNode, graphics_layers_read_alike},
    scene_store::{
        Item, LayerRef, MotionState, OwnDrawsStamp, OwnedLeaf, RecordKind, SceneStore,
        TranslatedWrite,
    },
};

pub(super) fn translate_tracking_hits(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    layer: RecordId,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    ancestors: TranslateAncestorContext<'_>,
) -> Option<GraphChanges> {
    let held = holds_hit_geometry(store.layer(layer));
    try_translate_scrolled_layer(applier, store, layer, dirty_nodes, ancestors)
        .then(|| GraphChanges::hits(held || holds_hit_geometry(store.layer(layer))))
}

// Whether `layer` or a record beneath it handles pointers, or it is a
// space.
pub(super) fn holds_hit_geometry(layer: LayerRef<'_>) -> bool {
    layer.has_hit_targets() || layer.graphics_layer().space.is_some()
}

enum BareTranslatePrep {
    Done(bool),
    Mixed(SlicesWrite),
}

// The wrapper records of a node's outer draws, outermost first, around the
// record of its content.
struct WrapperChain {
    wrappers: smallvec::SmallVec<[RecordId; 4]>,
    inner: RecordId,
    size: Size,
    placement: Point,
}

fn prepare_translate_layer(
    applier: &MemoryApplier,
    store: &mut SceneStore,
    (container, wrapping): (RecordId, Wrapping),
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    ancestors: TranslateAncestorContext<'_>,
    data: &SnapshotNodeData<'_>,
    scratch: &mut TranslateScratch,
) -> Option<SlicesWrite> {
    let inherited = ancestors.inherited;
    let SnapshotNodeData {
        layout_state,
        modifier_slices,
        children: fresh_children,
        window_root,
    } = data;
    let layout_state = if *window_root {
        layout_state.at_origin()
    } else {
        *layout_state
    };
    let ownership = LeafOwnership::from_layout(modifier_slices);
    if ownership == LeafOwnership::Disallowed && store.layer(container).has_owned_leaves() {
        return None;
    }
    // The container's own draws and text are recorded again around the
    // children it keeps: an unchanged draw reuses its recording, while
    // building the container anew lowered every child layer beneath it too.
    let translated = translated_container(
        store,
        container,
        &layout_state,
        modifier_slices,
        inherited,
        wrapping,
    )?;
    let inputs = TranslateInputs {
        layout_state: &layout_state,
        modifier_slices,
        fresh_children: *fresh_children,
        ancestors,
    };
    prepare_mixed_branch(
        applier,
        store,
        (container, ownership),
        translated,
        dirty_nodes,
        scratch,
        inputs,
    )
}

fn try_translate_scrolled_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    container: RecordId,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    ancestors: TranslateAncestorContext<'_>,
) -> bool {
    let Some(node_id) = layer_identity(store.layer(container)) else {
        return false;
    };
    if store.layer(container).kind() != RecordKind::Wrapper {
        return try_translate_bare_layer(
            applier,
            store,
            node_id,
            container,
            dirty_nodes,
            ancestors,
        );
    }
    try_translate_wrapped_layer(applier, store, node_id, container, dirty_nodes, ancestors)
}

fn try_translate_bare_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    node_id: NodeId,
    container: RecordId,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    ancestors: TranslateAncestorContext<'_>,
) -> bool {
    with_translate_scratch(|scratch| {
        let Some(prep) = read_node_data_with_applier(applier, node_id, |data, applier| {
            if draws_text_alone(store, container)
                && let Some(done) = translate_leaf_text(store, container, &data, ancestors)
            {
                return BareTranslatePrep::Done(done);
            }
            match prepare_translate_layer(
                applier,
                store,
                (container, Wrapping::Bare),
                dirty_nodes,
                ancestors,
                &data,
                scratch,
            ) {
                Some(slices_write) => BareTranslatePrep::Mixed(slices_write),
                None => BareTranslatePrep::Done(false),
            }
        }) else {
            return false;
        };
        let slices_write = match prep {
            BareTranslatePrep::Done(done) => return done,
            BareTranslatePrep::Mixed(slices_write) => slices_write,
        };
        let prepared = &scratch.prep.branch;
        let mut reconciled = reconcile_mixed_branch(
            applier,
            store,
            container,
            prepared,
            dirty_nodes,
            &mut scratch.children,
        );
        if !prepared.own_draws
            && let ReconciledMixedBranch::KeptInOrder {
                old_range,
                owned_mutated,
            } = &reconciled
        {
            return finish_kept_in_order(
                store,
                container,
                None,
                (prepared, slices_write),
                (old_range.start..old_range.end, *owned_mutated),
            );
        }
        read_node_data(applier, node_id, |data| {
            finish_mixed_branch(
                store,
                container,
                &data.modifier_slices,
                (prepared, slices_write),
                &mut reconciled,
                &scratch.children.leaving_owned_nodes,
            )
        })
        .unwrap_or(false)
    })
}

fn try_translate_wrapped_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    node_id: NodeId,
    container: RecordId,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    ancestors: TranslateAncestorContext<'_>,
) -> bool {
    with_translate_scratch(|scratch| {
        let Some(Some(slices_write)) =
            read_node_data_with_applier(applier, node_id, |data, applier| {
                let slices = &data.modifier_slices;
                let levels = wrapper_levels(node_id, slices);
                if levels.is_empty() {
                    return None;
                }
                let size = data.layout_state.size();
                let placement = data.layout_state.position();
                let (wrappers, inner) = collect_wrapper_chain(store, container, node_id)?;
                if wrappers.len() != levels.len()
                    || !wrappers.iter().zip(levels.iter()).all(|(&wrapper, level)| {
                        let (local_bounds, _) = wrapper_bounds(level, size);
                        let expected = level
                            .outer
                            .and_then(|outer| shaped_outer_graphics_layer(outer, local_bounds));
                        retained_wrapper_matches_layout(store.layer(wrapper), level, size)
                            && graphics_layers_read_alike(
                                store.graphics_layer(wrapper),
                                expected.as_deref(),
                            )
                    })
                {
                    return None;
                }
                let slices_write = prepare_translate_layer(
                    applier,
                    store,
                    (inner, Wrapping::Wrapped),
                    dirty_nodes,
                    ancestors,
                    &data,
                    scratch,
                )?;
                scratch.prep.wrapper_chain = Some(WrapperChain {
                    wrappers,
                    inner,
                    size,
                    placement,
                });
                Some(slices_write)
            })
        else {
            return false;
        };
        let done = {
            let Some(chain) = &scratch.prep.wrapper_chain else {
                return false;
            };
            let prepared = &scratch.prep.branch;
            let mut reconciled = reconcile_mixed_branch(
                applier,
                store,
                chain.inner,
                prepared,
                dirty_nodes,
                &mut scratch.children,
            );
            read_node_data(applier, node_id, |data| {
                if !finish_mixed_branch(
                    store,
                    chain.inner,
                    &data.modifier_slices,
                    (prepared, slices_write),
                    &mut reconciled,
                    &scratch.children.leaving_owned_nodes,
                ) {
                    return false;
                }
                finish_translated_wrappers(
                    store,
                    node_id,
                    &data.modifier_slices,
                    chain,
                    ancestors.inherited.parent_content_offset,
                )
            })
            .unwrap_or(false)
        };
        scratch.prep.wrapper_chain = None;
        done
    })
}

fn finish_translated_wrappers(
    store: &mut SceneStore,
    node_id: NodeId,
    slices: &super::SlicesView<'_>,
    chain: &WrapperChain,
    parent_content_offset: Point,
) -> bool {
    let levels = wrapper_levels(node_id, slices);
    if levels.len() != chain.wrappers.len() {
        return false;
    }
    let draws = DrawTarget {
        size: chain.size,
        motion_context_animated: store.layer(chain.inner).motion_context_animated(),
        paint: None,
    };
    let before_wrappers: smallvec::SmallVec<[OwnDrawsStamp; 4]> = chain
        .wrappers
        .iter()
        .map(|&wrapper| OwnDrawsStamp::of(store.layer(wrapper), || true))
        .collect();
    for index in 0..chain.wrappers.len() {
        let kept = chain
            .wrappers
            .get(index + 1)
            .copied()
            .unwrap_or(chain.inner);
        clear_wrapper_draws(store, chain.wrappers[index], kept);
    }
    let place = WrapperPlacement {
        placement: chain.placement,
        parent_content_offset,
    };
    write_wrapper_chain(store, &chain.wrappers, chain.inner, &levels, place, draws);
    for (&wrapper, &before_own) in chain.wrappers.iter().zip(before_wrappers.iter()).rev() {
        store.note_redraw(wrapper, before_own);
    }
    true
}

#[derive(Clone, Copy)]
pub(super) struct TranslatedContainer {
    pub(super) node_id: NodeId,
    // Whether the container took a new size, which noted a content change.
    pub(super) resized: bool,
}

impl TranslatedContainer {
    // What `container` draws of its own as the step finds it. `draws` tells
    // whether it draws anything of its own before the step or after it.
    #[inline]
    pub(super) fn own_draws(
        self,
        container: LayerRef<'_>,
        draws: impl FnOnce() -> bool,
    ) -> OwnDrawsStamp {
        if self.resized {
            return OwnDrawsStamp::Noted;
        }
        OwnDrawsStamp::of(container, draws)
    }
}

pub(super) fn translated_container(
    store: &mut SceneStore,
    container: RecordId,
    layout_state: &LayoutState,
    modifier_slices: &ModifierNodeSlices,
    inherited: Inherited,
    wrapping: Wrapping,
) -> Option<TranslatedContainer> {
    if cranpose_core::DIAGNOSTICS.disable_scroll_translate.is_set() {
        return None;
    }
    let layer = store.layer(container);
    let node_id = layer.node_id()?;
    if !layout_state.is_placed() {
        return None;
    }
    let translated_content_context = modifier_slices.translated_content_context();
    if (modifier_slices.has_outer_wrapper() && wrapping == Wrapping::Bare)
        || translated_content_context != layer.translated_content_context()
    {
        return None;
    }
    if modifier_slices.clip_to_bounds() != layer.clip_to_bounds() {
        return None;
    }
    // A resized container keeps its children: only its bounds and the clip
    // shaped to them follow its size. Any other change to its graphics layer
    // may change what its children inherit.
    let current = shaped_graphics_layer(modifier_slices, layer.local_bounds());
    if !graphics_layers_read_alike(store.graphics_layer(container), current.as_deref()) {
        return None;
    }
    let own_motion = if modifier_slices.motion_context_animated() {
        MotionState::Animated
    } else {
        MotionState::Settled
    };
    let inherited_motion = if inherited.motion_context_animated {
        MotionState::Animated
    } else {
        MotionState::Settled
    };
    store.set_motion_context(container, own_motion, inherited_motion);
    let (local_bounds, node_bounds) = layer_and_node_bounds(modifier_slices, layout_state.size());
    let resized = local_bounds != store.layer(container).local_bounds();
    let mut changed = false;
    if resized {
        let shaped = shaped_graphics_layer(modifier_slices, local_bounds);
        changed = store
            .write_graphics_layer(container, shaped.as_deref())
            .changed();
    }
    changed |= set_bounds(store, container, local_bounds, node_bounds);
    // A resize is more than the move of the content a translate step notes
    // alone.
    if resized {
        store.note_resize(container);
    } else if changed {
        store.note_property_change(container);
    }
    Some(TranslatedContainer { node_id, resized })
}

#[derive(Clone, Copy)]
pub(super) enum OldChild {
    Record(Item),
    Owned(usize),
}

#[derive(Default)]
pub(crate) struct TranslateScratch {
    pub(super) prep: TranslatePrepScratch,
    pub(super) children: TranslateChildrenScratch,
}

#[derive(Default)]
pub(super) struct TranslatePrepScratch {
    pub(super) branch: PreparedMixedBranch,
    wrapper_chain: Option<WrapperChain>,
}

#[derive(Default)]
pub(super) struct TranslateChildrenScratch {
    pub(super) placed_fresh: Vec<PlacedChild>,
    // Whether a child of `placed_fresh` enters or is a kept label that takes
    // its text again: slices the store has not seen.
    pub(super) fresh_slices: bool,
    pub(super) old_ids: Vec<NodeId>,
    pub(super) old_index_by_id: HashMap<NodeId, usize>,
    pub(super) old_children: Vec<OldChild>,
    pub(super) kept_old: Vec<bool>,
    pub(super) leaving_owned_nodes: Vec<NodeId>,
}

pub(super) struct PlacedChild {
    pub(super) id: NodeId,
    pub(super) geometry: PlacedGeometry,
    pub(super) old_index: Option<usize>,
    pub(super) kept: KeptChild,
}

pub(super) fn collect_placed_fresh(
    applier: &MemoryApplier,
    fresh_children: super::SnapshotChildren<'_>,
    placed_fresh: &mut Vec<PlacedChild>,
) {
    placed_fresh.clear();
    let mut layouts = applier.typed_nodes::<LayoutNode>();
    fresh_children.for_each(|id| {
        if let Some(geometry) = placed_geometry_in(&mut layouts, applier, id) {
            placed_fresh.push(PlacedChild {
                id,
                geometry,
                old_index: None,
                kept: KeptChild::Left,
            });
        }
    });
}

pub(super) fn classify_kept_child(
    placed: &mut PlacedChild,
    old_rect: Rect,
    text_alone: &dyn Fn() -> bool,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) -> Option<bool> {
    let fits = Rect::from_size(placed.geometry.size) == old_rect;
    placed.kept = match dirty_nodes.get_mut(&placed.id) {
        None if !fits => return None,
        None => KeptChild::Moved,
        Some(kind @ (NodeUpdate::Moved | NodeUpdate::MovedLayer)) if !fits => {
            *kind = NodeUpdate::Content;
            KeptChild::Left
        }
        Some(NodeUpdate::Moved) => {
            dirty_nodes.remove(&placed.id);
            KeptChild::Moved
        }
        // The child moves with the others; the walk beneath the container
        // then gives it its new layer properties or draws where it now lies.
        Some(NodeUpdate::Layer | NodeUpdate::Draws) if fits => KeptChild::Moved,
        Some(NodeUpdate::Content) if text_alone() => KeptChild::Retexted,
        Some(_) => KeptChild::Left,
    };
    Some(matches!(placed.kept, KeptChild::Retexted))
}

#[inline(never)]
pub(super) fn match_child_ids(
    old_ids: &[NodeId],
    placed_fresh: &mut [PlacedChild],
    old_index_by_id: &mut HashMap<NodeId, usize>,
) {
    let unchanged = old_ids.len() == placed_fresh.len()
        && old_ids
            .iter()
            .zip(placed_fresh.iter())
            .all(|(&old_id, placed)| old_id == placed.id);
    if unchanged {
        for (index, placed) in placed_fresh.iter_mut().enumerate() {
            placed.old_index = Some(index);
        }
        return;
    }
    let (mut lowest, mut highest) = (NodeId(usize::MAX), NodeId(0));
    for &id in old_ids {
        lowest = lowest.min(id);
        highest = highest.max(id);
    }
    match_old_children(old_ids, lowest..=highest, placed_fresh, old_index_by_id);
}

const MATCH_SEARCHES: usize = 16;

fn match_old_children(
    old_ids: &[NodeId],
    old_id_range: RangeInclusive<NodeId>,
    placed_fresh: &mut [PlacedChild],
    old_index_by_id: &mut HashMap<NodeId, usize>,
) {
    let mut cursor = 0;
    let mut searches = 0;
    let mut mapped = false;
    for placed in placed_fresh {
        let old_index = if old_ids.get(cursor) == Some(&placed.id) {
            Some(cursor)
        } else if !old_id_range.contains(&placed.id) {
            None
        } else if searches < MATCH_SEARCHES {
            searches += 1;
            old_ids.iter().position(|&id| id == placed.id)
        } else {
            if !mapped {
                old_index_by_id.clear();
                old_index_by_id.extend(old_ids.iter().enumerate().map(|(index, &id)| (id, index)));
                mapped = true;
            }
            old_index_by_id.get(&placed.id).copied()
        };
        if let Some(index) = old_index {
            cursor = index + 1;
        }
        placed.old_index = old_index;
    }
}

// The items of a container a translate step parts: the children its own
// draws surround, those own draws, and the children that leave. The
// container holds them all until the step writes its new items.
pub(super) struct ItemParts {
    container: RecordId,
    // The container's items before the step, then the items/records that leave.
    items: Vec<Item>,
    // Owned leaves of the container before the step.
    old_owned: Vec<OwnedLeaf>,
    // Where the children lie among the items before the step.
    children: Range<usize>,
    // How many items the container held before the step.
    held: usize,
}

impl ItemParts {
    // Parts the items of `container`; a draw group counts as an own draw.
    pub(super) fn of(store: &mut SceneStore, container: RecordId) -> Self {
        let children = children_item_range(store, container);
        Self::of_range(store, container, children)
    }

    pub(super) fn of_range(
        store: &mut SceneStore,
        container: RecordId,
        children: Range<usize>,
    ) -> Self {
        let mut items = store.lists.take();
        items.extend_from_slice(store.items(container));
        let mut old_owned = store.lists.take_leaves();
        old_owned.extend_from_slice(store.owned_leaves(container));
        Self {
            container,
            held: items.len(),
            items,
            old_owned,
            children,
        }
    }

    pub(super) fn children_start(&self) -> usize {
        self.children.start
    }

    pub(super) fn old_owned(&self) -> &[OwnedLeaf] {
        &self.old_owned
    }

    pub(super) fn all_items(&self) -> &[Item] {
        &self.items
    }

    pub(super) fn push_leaving_item(&mut self, item: Item) {
        self.items.push(item);
    }

    pub(super) fn push_leaving_range(&mut self, range: Range<usize>) {
        self.items.extend_from_within(range);
    }

    pub(super) fn children(&self) -> &[Item] {
        &self.items[self.children.clone()]
    }

    // The container's own items in draw order, for the write of its
    // node's draws: those before its children, then those after them.
    pub(super) fn own_draws(&self) -> OwnDraws<'_> {
        OwnDraws::of(
            self.container,
            &self.items[..self.children.start],
            &self.items[self.children.end..self.held],
        )
    }

    // Removes the children that left once the container holds its new
    // items: a record made since takes no row a child the container held
    // until then.
    pub(super) fn remove_gone(&mut self, store: &mut SceneStore) {
        for &item in &self.items[self.held..] {
            store.remove_item(item);
        }
        self.give_back(store);
    }

    // Gives the lists back to the store's pools, which keep their capacity.
    pub(super) fn give_back(&mut self, store: &mut SceneStore) {
        store.lists.give(std::mem::take(&mut self.items));
        store.lists.give_leaves(std::mem::take(&mut self.old_owned));
    }
}

pub(super) fn children_item_range(store: &SceneStore, container: RecordId) -> Range<usize> {
    let items = store.items(container);
    let old_owned = store.owned_leaves(container);
    let is_child = |item: &Item| {
        item.as_child()
            .is_some_and(|child| store.kind(child) != RecordKind::DrawGroup)
    };
    let first_owned = old_owned.first().map(|leaf| leaf.item_start());
    let first = if first_owned == Some(0) {
        0
    } else {
        let first_record = items.iter().position(is_child);
        match (first_record, first_owned) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => items.len(),
        }
    };
    let end_owned = old_owned
        .last()
        .map(|leaf| leaf.item_start() + leaf.item_len());
    let end = if end_owned == Some(items.len()) {
        items.len()
    } else {
        let end_record = items.iter().rposition(is_child).map(|last| last + 1);
        match (end_record, end_owned) {
            (Some(a), Some(b)) => a.max(b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => first,
        }
    };
    first..end
}

#[inline(never)]
pub(super) fn write_own_content_around_children(
    store: &mut SceneStore,
    container: RecordId,
    (list, own): (&mut Vec<Item>, &mut OwnDraws<'_>),
    modifier_slices: &ModifierNodeSlices,
    size: Size,
) -> usize {
    if modifier_slices.draw_commands()[modifier_slices.outer_draw_command_count()..].is_empty()
        && !modifier_slices.has_text()
    {
        return 0;
    }
    let kept = list.len();
    let draws = DrawTarget {
        size,
        motion_context_animated: store.layer(container).motion_context_animated(),
        paint: Some(GroupPaint::Record(container)),
    };
    let mut before_len = 0usize;
    write_node_content(
        store,
        container,
        (list, own),
        modifier_slices,
        draws,
        (kept, 0),
        |_, list| {
            before_len = list.len() - kept;
        },
    );
    before_len
}

#[inline(never)]
pub(super) fn apply_translated_container_placement(
    store: &mut SceneStore,
    container: RecordId,
    layout_state: &LayoutState,
    parent_content_offset: Point,
) {
    let position = layout_state.position();
    let transform = placing_transform(
        store.layer(container).local_bounds(),
        position,
        store.graphics_layer(container),
        parent_content_offset,
    );
    store.set_placement(container, position, transform);
}

// Whether a translate step of `container`, a layer of a node with `slices`
// that places the children of `scratch`, reads where the layer lies in the
// window: the node publishes window origins, a record beneath it does, or a
// child that enters or takes its text again may, with slices the store has
// not seen.
fn reads_window_origin(
    slices: &ModifierNodeSlices,
    container: LayerRef<'_>,
    scratch: &TranslateChildrenScratch,
) -> bool {
    modifier_slices_have_origin_sinks(slices)
        || container.has_origin_sinks()
        || scratch.fresh_slices
}

// Publishes the window geometry of `container`, the layer a translate step
// places the children of `scratch` in, and records what its children inherit
// directly into `target`.
#[inline(never)]
fn publish_translated_geometry(
    store: &SceneStore,
    container: RecordId,
    scratch: &TranslateChildrenScratch,
    layout_state: &LayoutState,
    slices: &ModifierNodeSlices,
    parent_abs: ParentOrigin<'_>,
    target: &mut TranslateGeometry,
) {
    let layer = store.layer(container);
    let parent_abs = if reads_window_origin(slices, layer, scratch) {
        parent_abs.resolve(store)
    } else {
        None
    };
    target.publish_and_store(
        layout_state,
        slices,
        layer.graphics_layer(),
        layer.local_bounds(),
        parent_abs,
    );
}

fn with_translate_scratch<R>(f: impl FnOnce(&mut TranslateScratch) -> R) -> R {
    crate::thread_state::with(|state| match state.translate_scratch.try_borrow_mut() {
        Ok(mut scratch) => f(&mut scratch),
        Err(_) => f(&mut TranslateScratch::default()),
    })
}

#[derive(Clone, Copy)]
pub(super) struct TranslateInputs<'a, 's> {
    pub(super) layout_state: &'a LayoutState,
    pub(super) modifier_slices: &'a super::SlicesView<'s>,
    pub(super) fresh_children: super::SnapshotChildren<'a>,
    pub(super) ancestors: TranslateAncestorContext<'a>,
}

pub(super) fn publish_translated_geometry_for(
    store: &SceneStore,
    container: RecordId,
    scratch: &TranslateChildrenScratch,
    inputs: TranslateInputs<'_, '_>,
    target: &mut TranslateGeometry,
) {
    publish_translated_geometry(
        store,
        container,
        scratch,
        inputs.layout_state,
        inputs.modifier_slices,
        inputs.ancestors.parent_abs,
        target,
    );
}

#[inline(never)]
// `own_slices` holds the node's slices when it draws anything of its own.
pub(super) fn finish_kept_children_layer(
    store: &mut SceneStore,
    container: RecordId,
    old_range: Range<usize>,
    (own_slices, size, slices_write, before_own): (
        Option<&super::SlicesView<'_>>,
        Size,
        SlicesWrite,
        OwnDrawsStamp,
    ),
) -> bool {
    let has_old_own = old_range.start > 0 || old_range.end < store.items(container).len();
    if own_slices.is_none() && !has_old_own {
        store.write_translated(container, slices_write.into_write(None, before_own));
        return true;
    }
    let mut old_items = store.lists.take();
    old_items.extend_from_slice(store.items(container));
    let mut list = store.lists.take();
    let mut own = OwnDraws::of(
        container,
        &old_items[..old_range.start],
        &old_items[old_range.end..],
    );
    let mut new_before = 0usize;
    if let Some(modifier_slices) = own_slices {
        let draws = DrawTarget {
            size,
            motion_context_animated: store.layer(container).motion_context_animated(),
            paint: Some(GroupPaint::Record(container)),
        };
        write_node_content(
            store,
            container,
            (&mut list, &mut own),
            modifier_slices,
            draws,
            (0, 0),
            |_, list| {
                new_before = list.len();
                list.extend_from_slice(&old_items[old_range.clone()]);
            },
        );
    } else {
        list.extend_from_slice(&old_items[old_range.clone()]);
    }
    let delta = new_before as isize - old_range.start as isize;
    if !store.shift_owned_leaf_starts(container, delta) {
        own.finish(store);
        store.lists.give(list);
        store.lists.give(old_items);
        return false;
    }
    store.write_translated(container, slices_write.into_write(Some(&list), before_own));
    store.lists.give(list);
    own.finish(store);
    store.lists.give(old_items);
    true
}

#[inline(never)]
pub(super) fn finish_translated_layer(
    store: &mut SceneStore,
    container: RecordId,
    (modifier_slices, size, slices_write, before_own): (
        &super::SlicesView<'_>,
        Size,
        SlicesWrite,
        OwnDrawsStamp,
    ),
    (parts, list, new_owned, leaving_owned): (
        &mut ItemParts,
        &mut Vec<Item>,
        &mut Vec<OwnedLeaf>,
        &[NodeId],
    ),
) -> bool {
    let mut own = parts.own_draws();
    let new_before = write_own_content_around_children(
        store,
        container,
        (list, &mut own),
        modifier_slices,
        size,
    );
    if new_before > 0 {
        for leaf in new_owned.iter_mut() {
            *leaf = leaf
                .shifted(new_before as isize)
                .expect("owned leaf offset stays within u16");
        }
    }
    store.write_translated(container, slices_write.into_write(Some(list), before_own));
    let owned_changed = store.replace_owned_leaves(container, new_owned, leaving_owned);
    store.lists.give(std::mem::take(list));
    store.lists.give_leaves(std::mem::take(new_owned));
    own.finish(store);
    parts.remove_gone(store);
    owned_changed
}

// What a translate step writes into `container`, a layer of a node with
// `slices` placed against the content offset the store holds, past its
// children: `items` when the step wrote them.
pub(super) fn translated_write<'a>(
    store: &SceneStore,
    container: RecordId,
    slices: &super::SlicesView<'_>,
    items: Option<&'a [Item]>,
    before_own_draws: OwnDrawsStamp,
) -> TranslatedWrite<'a> {
    SlicesWrite::of(store, container, slices).into_write(items, before_own_draws)
}

// What a translate step writes of the slices of `container`'s node, read
// while the step holds the node: its last phase, past the children, then
// needs the node again only for its own draws.
pub(super) struct SlicesWrite {
    translated_content_offset: Option<Point>,
    hit_test: Option<HitTestNode>,
    origin_sinks: bool,
}

impl SlicesWrite {
    pub(super) fn of(
        store: &SceneStore,
        container: RecordId,
        slices: &super::SlicesView<'_>,
    ) -> Self {
        let translated = store.layer(container).translated_content_context();
        Self {
            translated_content_offset: translated.then(|| {
                slices
                    .translated_content_offset()
                    .unwrap_or_else(|| store.content_offset(container))
            }),
            hit_test: hit_test_from_slices(slices),
            origin_sinks: modifier_slices_have_origin_sinks(slices),
        }
    }

    pub(super) fn into_write(
        self,
        items: Option<&[Item]>,
        before_own_draws: OwnDrawsStamp,
    ) -> TranslatedWrite<'_> {
        TranslatedWrite {
            translated_content_offset: self.translated_content_offset,
            items,
            hit_test: self.hit_test,
            origin_sinks: self.origin_sinks,
            before_own_draws,
        }
    }
}
