// Reconciling children of a container that owns simple leaves during a
// translate step: keeps unchanged owned leaves, shifts or retexts moved and
// relabeled ones, lowers entering leaves directly into the parent, and frees
// leaving items cleanly.

use std::ops::Range;

use cranpose_core::{MemoryApplier, NodeId, RecordId, collections::map::HashMap};
use cranpose_ui::Rect;

use super::{
    KeptChild, LowerContext, TranslateAncestorContext, TranslateGeometry, child_identity,
    forget_dirty_node, move_kept_child,
    owned_leaf::{
        ChildSink, LeafOwnership, OwnedLeafUpdate, can_demote_leaf, lower_child_into,
        move_kept_owned_leaf, retext_kept_owned_leaf, update_owned_leaf_slot,
    },
    text_node,
    translate_layer::{
        ItemParts, OldChild, PlacedChild, SlicesWrite, TranslateChildrenScratch, TranslateInputs,
        TranslateScratch, TranslatedContainer, apply_translated_container_placement,
        children_item_range, classify_kept_child, collect_placed_fresh, finish_kept_children_layer,
        finish_translated_layer, match_child_ids, publish_translated_geometry_for,
    },
};
use crate::{
    NodeUpdate,
    scene_store::{Item, ItemKind, OwnDrawsStamp, OwnedLeaf, RecordKind, SceneStore},
};

fn fill_old_children(
    items: &[Item],
    old_owned: &[OwnedLeaf],
    children_range: Range<usize>,
    out: &mut Vec<OldChild>,
) {
    out.clear();
    let mut pos = children_range.start;
    let end = children_range.end;
    let mut leaf_cursor = 0usize;
    while pos < end {
        while leaf_cursor < old_owned.len() && old_owned[leaf_cursor].item_start() == pos {
            out.push(OldChild::Owned(leaf_cursor));
            pos += old_owned[leaf_cursor].item_len();
            leaf_cursor += 1;
        }
        if pos < end {
            out.push(OldChild::Record(items[pos]));
            pos += 1;
        }
    }
    while leaf_cursor < old_owned.len() {
        out.push(OldChild::Owned(leaf_cursor));
        leaf_cursor += 1;
    }
}

fn old_child_identity(
    store: &SceneStore,
    old_owned: &[OwnedLeaf],
    child: OldChild,
) -> Option<NodeId> {
    match child {
        OldChild::Record(item) => child_identity(store, item),
        OldChild::Owned(idx) => Some(old_owned[idx].node_id()),
    }
}

fn old_child_fit(
    store: &SceneStore,
    items: &[Item],
    old_owned: &[OwnedLeaf],
    old_child: OldChild,
) -> Option<(Rect, bool)> {
    match old_child {
        OldChild::Record(item) => {
            let child = item.as_child()?;
            let layer = store.layer(child);
            let text_alone = match layer.kind() {
                RecordKind::Leaf => text_node::text_alone(store.items(child)),
                RecordKind::Layer | RecordKind::Wrapper | RecordKind::DrawGroup => {
                    text_node::draws_text_alone(store, child)
                }
            };
            Some((layer.node_rect(), text_alone))
        }
        OldChild::Owned(idx) => {
            let leaf = old_owned[idx];
            let text_alone =
                leaf.item_len() == 1 && items[leaf.item_start()].kind() == ItemKind::Text;
            Some((leaf.node_rect(), text_alone))
        }
    }
}

fn classify_mixed_child(
    store: &SceneStore,
    items: &[Item],
    old_owned: &[OwnedLeaf],
    old_child: OldChild,
    placed: &mut PlacedChild,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) -> Option<bool> {
    let (old_rect, text_alone) = old_child_fit(store, items, old_owned, old_child)?;
    classify_kept_child(placed, old_rect, &|| text_alone, dirty_nodes)
}

fn children_kept_in_order(
    applier: &mut MemoryApplier,
    store: &SceneStore,
    ownership: LeafOwnership,
    scratch: &TranslateChildrenScratch,
) -> bool {
    if scratch.placed_fresh.len() != scratch.old_children.len() {
        return false;
    }
    scratch
        .placed_fresh
        .iter()
        .enumerate()
        .all(|(index, placed)| {
            if placed.old_index != Some(index) {
                return false;
            }
            match scratch.old_children[index] {
                OldChild::Record(item) => {
                    !(matches!(placed.kept, KeptChild::Left | KeptChild::Retexted)
                        && item.as_child().is_some_and(|record| {
                            can_demote_leaf(applier, store, record, placed.id, ownership)
                        }))
                }
                OldChild::Owned(_) => true,
            }
        })
}

fn try_update_kept_owned_in_place(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (container, ownership): (RecordId, LeafOwnership),
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    scratch: &mut TranslateChildrenScratch,
) -> (bool, bool) {
    let mut mutated = false;
    let mut all_ok = true;
    for (&old_child, placed) in scratch
        .old_children
        .iter()
        .zip(scratch.placed_fresh.iter_mut())
    {
        let OldChild::Owned(idx) = old_child else {
            continue;
        };
        match placed.kept {
            KeptChild::Moved => continue,
            KeptChild::Retexted => {
                let leaf = store.owned_leaves(container)[idx];
                let old_item = store.items(container)[leaf.item_start()];
                if let Some(updated) = retext_kept_owned_leaf(
                    applier,
                    store,
                    (container, old_item, leaf),
                    leaf.item_start(),
                ) {
                    store.update_owned_leaf(container, idx, updated);
                    dirty_nodes.remove(&placed.id);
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
                    .get(&placed.id)
                    .copied()
                    .unwrap_or(NodeUpdate::Content);
                match update_owned_leaf_slot(
                    applier,
                    store,
                    (container, idx, leaf),
                    (placed.id, kind, ownership),
                ) {
                    Some(OwnedLeafUpdate::Unchanged) => {
                        dirty_nodes.remove(&placed.id);
                        placed.kept = KeptChild::Moved;
                    }
                    Some(OwnedLeafUpdate::Updated) => {
                        dirty_nodes.remove(&placed.id);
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

fn move_kept_children_in_place(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    container: RecordId,
    children: &TranslateAncestorContext<'_>,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    scratch: &TranslateChildrenScratch,
) -> bool {
    let mut owned_moved = false;
    for (&old_child, placed) in scratch.old_children.iter().zip(&scratch.placed_fresh) {
        match old_child {
            OldChild::Record(item) => {
                if let Some(record) = item.as_child() {
                    move_kept_child(applier, store, record, placed, children, dirty_nodes);
                }
            }
            OldChild::Owned(idx) => {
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
    // Whether the node draws anything of its own around its children.
    pub(super) own_draws: bool,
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
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    scratch: &mut TranslateScratch,
    inputs: TranslateInputs<'_, '_>,
) -> Option<SlicesWrite> {
    let old_range = children_item_range(store, container);
    let slices = inputs.modifier_slices;
    let own_draws = !slices.draw_commands()[slices.outer_draw_command_count()..].is_empty()
        || slices.has_text();
    let drawn = own_draws || old_range != (0..store.items(container).len());
    let before_own = translated.own_draws(drawn.then(|| store.layer(container)));
    translated_children_mixed(
        applier,
        store,
        container,
        old_range.clone(),
        dirty_nodes,
        inputs.fresh_children,
        &mut scratch.children,
    )?;
    let branch = &mut scratch.prep.branch;
    publish_translated_geometry_for(
        store,
        container,
        &scratch.children,
        inputs,
        &mut branch.geometry,
    );
    store.set_content_offset(container, branch.geometry.content_offset);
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
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    scratch: &mut TranslateChildrenScratch,
) -> ReconciledMixedBranch {
    let children = prepared.geometry.children_context(store.layer(container));
    let mut owned_mutated = false;
    if children_kept_in_order(applier, store, prepared.ownership, scratch) {
        let (all_ok, updated) = try_update_kept_owned_in_place(
            applier,
            store,
            (container, prepared.ownership),
            dirty_nodes,
            scratch,
        );
        owned_mutated = updated;
        if all_ok {
            owned_mutated |= move_kept_children_in_place(
                applier,
                store,
                container,
                &children,
                dirty_nodes,
                scratch,
            );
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
        (container, prepared.ownership),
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

fn translated_children_mixed(
    applier: &MemoryApplier,
    store: &SceneStore,
    container: RecordId,
    children_range: Range<usize>,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    fresh_children: super::SnapshotChildren<'_>,
    scratch: &mut TranslateChildrenScratch,
) -> Option<()> {
    let items = store.items(container);
    let old_owned = store.owned_leaves(container);
    fill_old_children(items, old_owned, children_range, &mut scratch.old_children);
    let placed_fresh = &mut scratch.placed_fresh;
    collect_placed_fresh(applier, fresh_children, placed_fresh);
    let old_ids = &mut scratch.old_ids;
    old_ids.clear();
    for &child in &scratch.old_children {
        old_ids.push(old_child_identity(store, old_owned, child)?);
    }
    match_child_ids(old_ids, placed_fresh, &mut scratch.old_index_by_id);
    let mut fresh_slices = false;
    for placed in placed_fresh.iter_mut() {
        let Some(old_index) = placed.old_index else {
            fresh_slices = true;
            continue;
        };
        fresh_slices |= classify_mixed_child(
            store,
            items,
            old_owned,
            scratch.old_children[old_index],
            placed,
            dirty_nodes,
        )?;
    }
    scratch.fresh_slices = fresh_slices;
    Some(())
}

fn reconcile_mixed_children(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (container, ownership): (RecordId, LeafOwnership),
    (parts, list, new_owned): (&mut ItemParts, &mut Vec<Item>, &mut Vec<OwnedLeaf>),
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    scratch: &mut TranslateChildrenScratch,
    children: TranslateAncestorContext<'_>,
) -> bool {
    scratch.leaving_owned_nodes.clear();
    scratch.kept_old.clear();
    scratch.kept_old.resize(scratch.old_children.len(), false);
    for placed in &scratch.placed_fresh {
        if let Some(old_index) = placed.old_index {
            scratch.kept_old[old_index] = true;
        }
    }
    for (index, &old_child) in scratch.old_children.iter().enumerate() {
        if scratch.kept_old[index] {
            continue;
        }
        match old_child {
            OldChild::Record(item) => {
                forget_dirty_node(store, item, dirty_nodes);
                parts.push_leaving_item(item);
            }
            OldChild::Owned(idx) => {
                let leaf = parts.old_owned()[idx];
                dirty_nodes.remove(&leaf.node_id());
                scratch.leaving_owned_nodes.push(leaf.node_id());
                parts.push_leaving_range(leaf.item_range());
            }
        }
    }
    let mut owned_mutated = false;
    let child_lower = LowerContext::beneath(children, store);
    for placed in &scratch.placed_fresh {
        let Some(old_index) = placed.old_index else {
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
        match scratch.old_children[old_index] {
            OldChild::Record(item) => {
                if matches!(placed.kept, KeptChild::Left | KeptChild::Retexted)
                    && item.as_child().is_some_and(|record| {
                        can_demote_leaf(applier, store, record, placed.id, ownership)
                    })
                {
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
            OldChild::Owned(idx) => {
                owned_mutated |= reconcile_kept_owned(
                    applier,
                    store,
                    (container, ownership, idx),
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
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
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
        dirty_nodes.remove(&node_id);
    }
}

fn reconcile_kept_owned(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (container, ownership, idx): (RecordId, LeafOwnership, usize),
    placed: &PlacedChild,
    (parts, list, new_owned): (&mut ItemParts, &mut Vec<Item>, &mut Vec<OwnedLeaf>),
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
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
            (container, parts.all_items()[old_range.start], old_leaf),
            list_start,
        )
        .inspect(|_| {
            list.push(parts.all_items()[old_range.start]);
            dirty_nodes.remove(&placed.id);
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
