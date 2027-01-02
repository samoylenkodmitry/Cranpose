// Reconciling children of a container that owns simple leaves during a
// translate step: keeps unchanged owned leaves, shifts or retexts moved and
// relabeled ones, lowers entering leaves directly into the parent, and frees
// leaving items cleanly.

use std::ops::Range;

use cranpose_core::{MemoryApplier, NodeId, RecordId};
use cranpose_ui_graphics::Point;

use super::{
    LowerContext, TranslateAncestorContext, TranslateGeometry,
    dirty_nodes::DirtyNodes,
    forget_dirty_node,
    kept_children::{HeldChildren, KeptChild, OldChild, PlacedChild, TranslateChildrenScratch},
    move_kept_child,
    owned_leaf::{
        ChildSink, LeafOwnership, OwnedLeafUpdate, can_demote_leaf, lower_child_into,
        move_kept_owned_leaf, retext_kept_owned_leaf, update_owned_leaf_slot,
    },
    translate_geometry::translate_retained_child,
    translate_layer::{
        ItemParts, SlicesWrite, TranslateInputs, TranslateScratch, TranslatedContainer,
        apply_translated_container_placement, finish_kept_children_layer, finish_translated_layer,
        publish_translated_geometry_for,
    },
};
use crate::{
    NodeUpdate,
    scene_store::{Item, OwnDrawsStamp, OwnedLeaf, SceneStore},
};

// Whether a child the step keeps as a record of its own became one the
// container can own.
fn demotes_a_leaf(
    applier: &mut MemoryApplier,
    store: &SceneStore,
    ownership: LeafOwnership,
    scratch: &TranslateChildrenScratch,
) -> bool {
    let mut placed = scratch.placed_fresh.iter();
    scratch.may_demote && placed.any(|placed| demotes(applier, store, placed, ownership))
}

fn demotes(
    applier: &mut MemoryApplier,
    store: &SceneStore,
    placed: &PlacedChild,
    ownership: LeafOwnership,
) -> bool {
    let Some(OldChild::Record(item)) = placed.old else {
        return false;
    };
    placed.kept != KeptChild::Moved
        && item
            .as_child()
            .is_some_and(|record| can_demote_leaf(applier, store, record, placed.id, ownership))
}

fn try_update_kept_owned_in_place(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (container, ownership): (RecordId, LeafOwnership),
    dirty_nodes: &mut DirtyNodes,
    scratch: &mut TranslateChildrenScratch,
) -> (bool, bool) {
    let mut mutated = false;
    let mut all_ok = true;
    if !scratch.leaves_changed {
        return (all_ok, mutated);
    }
    for placed in &mut scratch.placed_fresh {
        let Some(OldChild::Owned(leaf)) = placed.old else {
            continue;
        };
        let idx = leaf as usize;
        match placed.kept {
            KeptChild::Moved => continue,
            KeptChild::Retexted => {
                let leaf = store.owned_leaves(container)[idx];
                let old_item = store.items(container)[leaf.item_start()];
                if let Some(updated) = retext_kept_owned_leaf(
                    applier,
                    store,
                    ((container, idx), old_item, leaf),
                    leaf.item_start(),
                ) {
                    store.update_retexted_leaf(container, idx, updated);
                    dirty_nodes.take(placed.id);
                    placed.kept = KeptChild::Moved;
                    mutated = true;
                } else {
                    placed.kept = KeptChild::Left;
                    all_ok = false;
                }
            }
            KeptChild::Left => {
                let leaf = store.owned_leaves(container)[idx];
                let kind = dirty_nodes
                    .update_of(placed.id)
                    .and_then(|update| *update)
                    .unwrap_or(NodeUpdate::Content);
                match update_owned_leaf_slot(
                    applier,
                    store,
                    (container, idx, leaf),
                    (placed.id, kind, ownership),
                ) {
                    Some(OwnedLeafUpdate::Unchanged) => {
                        dirty_nodes.take(placed.id);
                        placed.kept = KeptChild::Moved;
                    }
                    Some(OwnedLeafUpdate::Updated) => {
                        dirty_nodes.take(placed.id);
                        placed.kept = KeptChild::Moved;
                        mutated = true;
                    }
                    Some(OwnedLeafUpdate::ReconcileParent) | None => {
                        all_ok = false;
                    }
                }
            }
        }
    }
    (all_ok, mutated)
}

// Brings the children of `container`, which lie where they lay in its content,
// along with that content. Only the transform of a child with a graphics layer
// holds the offset of the content.
fn place_left_layers(store: &mut SceneStore, container: RecordId, content_offset: Point) {
    let mut left = HeldChildren::of(store, container).range();
    while let Some((step, child)) = store.items(container)[left.clone()]
        .iter()
        .enumerate()
        .filter_map(|(step, item)| item.as_child().map(|child| (step, child)))
        .find(|(_, child)| store.graphics_layer(*child).is_some())
    {
        left.start += step + 1;
        let position = store.origin_in_parent(child);
        translate_retained_child(store, child, position, content_offset);
    }
}

fn move_kept_children_in_place(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    container: RecordId,
    children: &TranslateAncestorContext<'_>,
    dirty_nodes: &mut DirtyNodes,
    scratch: &TranslateChildrenScratch,
) -> bool {
    if scratch.left {
        let content_offset = children.inherited.parent_content_offset;
        place_left_layers(store, container, content_offset);
        return false;
    }
    let mut owned_moved = false;
    for placed in &scratch.placed_fresh {
        match placed.old {
            None => {}
            Some(OldChild::Record(item)) => {
                if let Some(record) = item.as_child() {
                    move_kept_child(applier, store, record, placed, children, dirty_nodes);
                }
            }
            Some(OldChild::Owned(leaf)) => {
                let idx = leaf as usize;
                let leaf = store.owned_leaves(container)[idx];
                if leaf.origin() != placed.geometry.position {
                    store.update_owned_leaf(
                        container,
                        idx,
                        leaf.with_origin(placed.geometry.position),
                    );
                    owned_moved = true;
                }
            }
        }
    }
    owned_moved
}

#[derive(Default)]
pub(super) struct PreparedMixedBranch {
    pub(super) ownership: LeafOwnership,
    pub(super) old_range: Range<usize>,
    pub(super) before_own: OwnDrawsStamp,
    pub(super) size: cranpose_ui::Size,
    pub(super) geometry: TranslateGeometry,
    // Whether the step gave the container another content offset.
    pub(super) content_moved: bool,
    // Whether the node draws anything of its own around its children.
    pub(super) own_draws: bool,
}

impl PreparedMixedBranch {
    // Whether `children`, which the container keeps in order, take a place
    // from it: a child that lies where it lay takes none from an unmoved
    // container beneath which no node reads its origin.
    fn places(&self, children: &TranslateChildrenScratch) -> bool {
        children.moves || self.content_moved || self.geometry.child_abs().is_some()
    }

    // Whether the step leaves `children` as they are.
    pub(super) fn leaves_alone(&self, children: &TranslateChildrenScratch) -> bool {
        children.in_order
            && !children.may_demote
            && !children.leaves_changed
            && !self.places(children)
    }
}

pub(super) enum ReconciledMixedBranch {
    KeptInOrder {
        old_range: Range<usize>,
        owned_mutated: bool,
    },
    Rebuilt {
        parts: ItemParts,
        list: Vec<Item>,
        new_owned: Vec<OwnedLeaf>,
        owned_mutated: bool,
    },
}

// Phase 1 (read-only borrow of `applier`): validates children, populates
// `scratch`, and writes the container's translated header state.
#[inline(never)]
pub(super) fn prepare_mixed_branch(
    applier: &MemoryApplier,
    store: &mut SceneStore,
    (container, ownership): (RecordId, LeafOwnership),
    translated: TranslatedContainer,
    dirty_nodes: &mut DirtyNodes,
    scratch: &mut TranslateScratch,
    inputs: TranslateInputs<'_, '_>,
) -> Option<SlicesWrite> {
    let held = HeldChildren::of(store, container);
    let old_range = held.range();
    let slices = inputs.modifier_slices;
    let own_draws = slices.has_inner_draws() || slices.has_text();
    let before_own = translated.own_draws(store.layer(container), || {
        own_draws || old_range.len() != held.items.len()
    });
    if inputs.leaves_children(store.layer(container)) {
        scratch.children.leave();
    } else {
        scratch.children.pair(
            applier,
            held,
            old_range.clone(),
            inputs.fresh_children,
            dirty_nodes,
        )?;
    }
    let branch = &mut scratch.prep.branch;
    publish_translated_geometry_for(
        store,
        container,
        &scratch.children,
        inputs,
        &mut branch.geometry,
    );
    branch.content_moved = store.set_content_offset(container, branch.geometry.content_offset);
    apply_translated_container_placement(
        store,
        container,
        inputs.layout_state,
        inputs.ancestors.inherited.parent_content_offset,
    );
    branch.ownership = ownership;
    branch.old_range = old_range;
    branch.before_own = before_own;
    branch.size = inputs.layout_state.size();
    branch.own_draws = own_draws;
    Some(SlicesWrite::of(store, container, slices))
}

// Phase 2 (`&mut MemoryApplier`, parent not borrowed): reconciles or lowers
// child records and owned leaves.
#[inline(never)]
pub(super) fn reconcile_mixed_branch(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    container: RecordId,
    prepared: &PreparedMixedBranch,
    dirty_nodes: &mut DirtyNodes,
    scratch: &mut TranslateChildrenScratch,
) -> ReconciledMixedBranch {
    let children = prepared.geometry.children_context(store.layer(container));
    let ownership = prepared.ownership;
    let mut owned_mutated = false;
    if scratch.in_order && !demotes_a_leaf(applier, store, ownership, scratch) {
        let (all_ok, updated) = try_update_kept_owned_in_place(
            applier,
            store,
            (container, ownership),
            dirty_nodes,
            scratch,
        );
        owned_mutated = updated;
        if all_ok {
            if prepared.places(scratch) {
                owned_mutated |= move_kept_children_in_place(
                    applier,
                    store,
                    container,
                    &children,
                    dirty_nodes,
                    scratch,
                );
            }
            return ReconciledMixedBranch::KeptInOrder {
                old_range: prepared.old_range.clone(),
                owned_mutated,
            };
        }
    }
    let mut parts = ItemParts::of_range(store, container, prepared.old_range.clone());
    let mut list = store.lists.take();
    let mut new_owned = store.lists.take_leaves();
    owned_mutated |= reconcile_mixed_children(
        applier,
        store,
        (container, ownership),
        (&mut parts, &mut list, &mut new_owned),
        dirty_nodes,
        scratch,
        children,
    );
    ReconciledMixedBranch::Rebuilt {
        parts,
        list,
        new_owned,
        owned_mutated,
    }
}

// Phase 3 (read-only borrow of parent's slices): writes own draws and commits
// the translated record to `store`. The caller's read closure borrows
// `reconciled`: a rebuilt branch's lists go back to the store's pools out of
// it.
pub(super) fn finish_mixed_branch(
    store: &mut SceneStore,
    container: RecordId,
    modifier_slices: &super::SlicesView<'_>,
    (prepared, slices_write): (&PreparedMixedBranch, SlicesWrite),
    reconciled: &mut ReconciledMixedBranch,
    leaving_owned_nodes: &[NodeId],
) -> bool {
    match reconciled {
        ReconciledMixedBranch::KeptInOrder {
            old_range,
            owned_mutated,
        } => {
            let own_slices = prepared.own_draws.then_some(modifier_slices);
            finish_kept_in_order(
                store,
                container,
                own_slices,
                (prepared, slices_write),
                (old_range.start..old_range.end, *owned_mutated),
            )
        }
        ReconciledMixedBranch::Rebuilt {
            parts,
            list,
            new_owned,
            owned_mutated,
        } => {
            let owned_changed = finish_translated_layer(
                store,
                container,
                (
                    modifier_slices,
                    prepared.size,
                    slices_write,
                    prepared.before_own,
                ),
                (parts, list, new_owned, leaving_owned_nodes),
            );
            if owned_changed || *owned_mutated {
                store.note_rewrite(container, prepared.before_own);
            }
            true
        }
    }
}

// Phase 3 of a branch whose children stayed in order: `own_slices` holds
// the node's slices when it draws anything of its own; a node with none is
// not read again.
pub(super) fn finish_kept_in_order(
    store: &mut SceneStore,
    container: RecordId,
    own_slices: Option<&super::SlicesView<'_>>,
    (prepared, slices_write): (&PreparedMixedBranch, SlicesWrite),
    (old_range, owned_mutated): (Range<usize>, bool),
) -> bool {
    let done = finish_kept_children_layer(
        store,
        container,
        old_range,
        (own_slices, prepared.size, slices_write, prepared.before_own),
    );
    if done && owned_mutated {
        store.note_rewrite(container, prepared.before_own);
    }
    done
}

fn reconcile_mixed_children(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (container, ownership): (RecordId, LeafOwnership),
    (parts, list, new_owned): (&mut ItemParts, &mut Vec<Item>, &mut Vec<OwnedLeaf>),
    dirty_nodes: &mut DirtyNodes,
    scratch: &mut TranslateChildrenScratch,
    children: TranslateAncestorContext<'_>,
) -> bool {
    scratch.leaving_owned_nodes.clear();
    for &old_child in &scratch.leaving {
        match old_child {
            OldChild::Record(item) => {
                forget_dirty_node(store, item, dirty_nodes);
                parts.push_leaving_item(item);
            }
            OldChild::Owned(leaf) => {
                let leaf = parts.old_owned()[leaf as usize];
                dirty_nodes.take(leaf.node_id());
                scratch.leaving_owned_nodes.push(leaf.node_id());
                parts.push_leaving_range(leaf.item_range());
            }
        }
    }
    let mut owned_mutated = false;
    let child_lower = LowerContext::beneath(children, store);
    for placed in &scratch.placed_fresh {
        let Some(old_child) = placed.old else {
            lower_and_track_child(
                applier,
                store,
                (container, ownership),
                placed.id,
                child_lower,
                (list, new_owned),
                dirty_nodes,
            );
            continue;
        };
        match old_child {
            OldChild::Record(item) => {
                if scratch.may_demote && demotes(applier, store, placed, ownership) {
                    parts.push_leaving_item(item);
                    lower_and_track_child(
                        applier,
                        store,
                        (container, ownership),
                        placed.id,
                        child_lower,
                        (list, new_owned),
                        dirty_nodes,
                    );
                } else {
                    if let Some(record) = item.as_child() {
                        move_kept_child(applier, store, record, placed, &children, dirty_nodes);
                    }
                    list.push(item);
                }
            }
            OldChild::Owned(leaf) => {
                owned_mutated |= reconcile_kept_owned(
                    applier,
                    store,
                    (container, ownership, leaf as usize),
                    placed,
                    (parts, list, new_owned),
                    dirty_nodes,
                    child_lower,
                );
            }
        }
    }
    owned_mutated
}

fn lower_and_track_child(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (container, ownership): (RecordId, LeafOwnership),
    node_id: NodeId,
    child_lower: LowerContext,
    (list, new_owned): (&mut Vec<Item>, &mut Vec<OwnedLeaf>),
    dirty_nodes: &mut DirtyNodes,
) {
    if let Some(item) = lower_child_into(
        applier,
        store,
        (container, ownership),
        node_id,
        child_lower,
        Some(ChildSink {
            list,
            owned: new_owned,
            remaining: 1,
            #[cfg(feature = "window-damage")]
            content_offset: cranpose_ui::Point::default(),
            #[cfg(feature = "window-damage")]
            own_reach: None,
        }),
    ) {
        if let Some(record) = item.as_child() {
            store.note_content_change(record);
        }
        forget_dirty_node(store, item, dirty_nodes);
    } else {
        dirty_nodes.take(node_id);
    }
}

fn reconcile_kept_owned(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (container, ownership, idx): (RecordId, LeafOwnership, usize),
    placed: &PlacedChild,
    (parts, list, new_owned): (&mut ItemParts, &mut Vec<Item>, &mut Vec<OwnedLeaf>),
    dirty_nodes: &mut DirtyNodes,
    child_lower: LowerContext,
) -> bool {
    let old_leaf = parts.old_owned()[idx];
    let old_range = old_leaf.item_range();
    let list_start = list.len();
    let mut mutated = false;
    let updated = match placed.kept {
        KeptChild::Retexted if old_range.len() == 1 => retext_kept_owned_leaf(
            applier,
            store,
            (
                (container, idx),
                parts.all_items()[old_range.start],
                old_leaf,
            ),
            list_start,
        )
        .inspect(|_| {
            list.push(parts.all_items()[old_range.start]);
            dirty_nodes.take(placed.id);
            mutated = true;
        }),
        KeptChild::Moved => move_kept_owned_leaf(
            &parts.all_items()[old_range.clone()],
            old_leaf,
            placed.geometry.position,
            list,
        ),
        KeptChild::Retexted | KeptChild::Left => None,
    };
    if let Some(updated) = updated {
        new_owned.push(updated);
    } else {
        mutated = true;
        parts.push_leaving_range(old_range);
        lower_and_track_child(
            applier,
            store,
            (container, ownership),
            placed.id,
            child_lower,
            (list, new_owned),
            dirty_nodes,
        );
    }
    mutated
}
