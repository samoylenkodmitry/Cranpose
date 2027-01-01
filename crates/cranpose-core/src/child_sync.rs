use crate::{
    Applier, ChildList, ChildPlace, DeferredChildCleanup, DirtyBubble, DisposalBatch, NodeError,
    NodeId,
};

pub(crate) fn attach_child_at(
    applier: &mut dyn Applier,
    parent_id: NodeId,
    child_id: NodeId,
    place: ChildPlace,
    bubble: DirtyBubble,
) {
    let inserted = insert_child_with_reparenting(applier, parent_id, child_id);
    let moved = place.take_by(applier, parent_id, child_id);
    if inserted || moved {
        bubble.apply(applier, parent_id);
    } else if let Ok(child) = applier.get_mut(child_id) {
        let dirty_bubble = DirtyBubble {
            layout: child.layout_dirty(),
            measure: child.needs_measure() || child.descendant_needs_measure(),
            semantics: false,
        };
        dirty_bubble.apply_to_ancestors(applier, child_id);
    }
}

pub(crate) fn insert_child_with_reparenting(
    applier: &mut dyn Applier,
    parent_id: NodeId,
    child_id: NodeId,
) -> bool {
    if parent_id == child_id {
        debug_assert_ne!(
            parent_id, child_id,
            "a node cannot be attached as its own child"
        );
        return false;
    }

    let carried = release_from_other_parent(applier, parent_id, child_id);
    let inserted = applier
        .get_mut(parent_id)
        .is_ok_and(|parent_node| parent_node.insert_child(child_id));
    if inserted {
        note_structural("attach", parent_id, child_id);
        applier.record_structural_change(parent_id);
    }
    if let Ok(child_node) = applier.get_mut(child_id) {
        child_node.on_attached_to_parent(parent_id);
    }
    if carried != 0 {
        DirtyBubble::carry_on(applier, parent_id, carried);
    }
    inserted
}

// Takes `child_id` from its parent when that is another than `parent_id`,
// and returns the flags of the bubbles that passed it while it had no
// parent, which go on from `parent_id` once it takes the child. The bubbles
// that passed a child with no parent stopped at it: one bubble with their
// flags goes on from its new parent, and the batch keeps what its walks
// passed. A child that leaves another parent, or one whose passes the
// applier cannot tell, makes the batch forget.
fn release_from_other_parent(applier: &mut dyn Applier, parent_id: NodeId, child_id: NodeId) -> u8 {
    let old_parent = applier
        .get_mut(child_id)
        .ok()
        .and_then(|node| node.parent());
    match old_parent {
        Some(old_parent_id) if old_parent_id == parent_id => 0,
        None => applier.bubble_passes_of(child_id).unwrap_or_else(|| {
            applier.forget_bubble_passes();
            0
        }),
        Some(old_parent_id) => {
            applier.forget_bubble_passes();
            let removed = applier
                .get_mut(old_parent_id)
                .is_ok_and(|old_parent_node| old_parent_node.remove_child(child_id));
            if let Ok(child_node) = applier.get_mut(child_id) {
                child_node.on_removed_from_parent();
            }
            if removed {
                DirtyBubble::LAYOUT_AND_MEASURE.apply(applier, old_parent_id);
                note_structural("reparent-detach", old_parent_id, child_id);
                applier.record_structural_change(old_parent_id);
            }
            0
        }
    }
}

// Makes `children`, in their order, the children of `parent_id`: the parent
// takes the whole list at once, and one bubble from it marks it and its
// ancestors for all of them, where one a child would walk the same path for
// each. A child that the parent held stays attached. One that names another
// parent leaves it, also where this list held it already.
fn take_children(applier: &mut dyn Applier, parent_id: NodeId, children: &[NodeId]) {
    let mut carried = 0;
    for &child_id in children {
        let Ok(child_node) = applier.get_mut(child_id) else {
            continue;
        };
        if child_node.parent() == Some(parent_id) {
            child_node.on_attached_to_parent(parent_id);
            continue;
        }
        carried |= release_from_other_parent(applier, parent_id, child_id);
        if let Ok(child_node) = applier.get_mut(child_id) {
            child_node.on_attached_to_parent(parent_id);
        }
    }
    if let Ok(parent_node) = applier.get_mut(parent_id) {
        parent_node.update_children(children);
    }
    applier.record_structural_change(parent_id);
    if carried != 0 {
        DirtyBubble::carry_on(applier, parent_id, carried);
    }
    DirtyBubble::LAYOUT_AND_MEASURE.apply(applier, parent_id);
}

// Gives `parent_id`, a node the pass made, the `children` the pass made under
// it, each mounted under it already: the list goes in as it is, with no diff.
// The parent takes the marks an attach's bubble starts with, and the walk
// stops there: the nodes above it up to the made subtree's root are made and
// dirty too, and the attach of that root carries the dirt on.
pub(crate) fn join_made_children(
    applier: &mut dyn Applier,
    parent_id: NodeId,
    children: &[NodeId],
) {
    if children.is_empty() {
        return;
    }
    if !applier.join_made_children(parent_id, children) {
        return;
    }
    note_attached(parent_id, &[], children);
}

pub(crate) fn apply_remove_child(
    applier: &mut dyn Applier,
    parent_id: NodeId,
    child_id: NodeId,
    deferred_cleanup: &mut DisposalBatch,
) -> Result<(), NodeError> {
    detach_child_from_parent(applier, parent_id, child_id)?;
    defer_child_cleanup(applier, child_id, deferred_cleanup);
    Ok(())
}

fn defer_child_cleanup(
    applier: &mut dyn Applier,
    child_id: NodeId,
    deferred_cleanup: &mut DisposalBatch,
) {
    let generation = applier.node_generation(child_id);
    let removed_from_parent = if let Ok(node) = applier.get_mut(child_id) {
        node.parent().is_none()
    } else {
        return;
    };
    deferred_cleanup.push_deferred_child(DeferredChildCleanup {
        child_id,
        generation,
        removed_from_parent,
    });
}

pub(crate) fn detach_child_from_parent(
    applier: &mut dyn Applier,
    parent_id: NodeId,
    child_id: NodeId,
) -> Result<(), NodeError> {
    let removed = match applier.get_mut(parent_id) {
        Ok(parent_node) => parent_node.remove_child(child_id),
        Err(NodeError::Missing { .. }) => false,
        Err(err) => return Err(err),
    };
    if removed {
        DirtyBubble::LAYOUT_AND_MEASURE.apply(applier, parent_id);
        note_structural("detach", parent_id, child_id);
        applier.record_structural_change(parent_id);
    }
    release_child(applier, parent_id, child_id)
}

// Tells `child_id` that it left `parent_id`, where it names that parent.
fn release_child(
    applier: &mut dyn Applier,
    parent_id: NodeId,
    child_id: NodeId,
) -> Result<(), NodeError> {
    match applier.get_mut(child_id) {
        Ok(node) => match node.parent() {
            Some(existing_parent_id) if existing_parent_id == parent_id => {
                node.on_removed_from_parent();
                applier.forget_bubble_passes();
            }
            None => {}
            Some(_) => return Ok(()),
        },
        Err(NodeError::Missing { .. }) => return Ok(()),
        Err(err) => return Err(err),
    }

    Ok(())
}

pub(crate) fn cleanup_detached_child(
    applier: &mut dyn Applier,
    cleanup: DeferredChildCleanup,
) -> Result<(), NodeError> {
    if applier.node_generation(cleanup.child_id) != cleanup.generation {
        return Ok(());
    }

    let parent_id = match applier.get_mut(cleanup.child_id) {
        Ok(node) => node.parent(),
        Err(NodeError::Missing { .. }) => return Ok(()),
        Err(err) => return Err(err),
    };
    if parent_id.is_some() {
        return Ok(());
    }

    if let Ok(node) = applier.get_mut(cleanup.child_id) {
        if !cleanup.removed_from_parent {
            node.on_removed_from_parent();
        }
        node.unmount();
    }
    match applier.remove(cleanup.child_id) {
        Ok(()) | Err(NodeError::Missing { .. }) => Ok(()),
        Err(err) => Err(err),
    }
}

fn collect_current_children(applier: &mut dyn Applier, parent_id: NodeId) -> ChildList {
    let mut current = ChildList::new();
    if let Ok(node) = applier.get_mut(parent_id) {
        node.collect_children_into(&mut current);
    }
    current
}

fn sync_children(
    applier: &mut dyn Applier,
    parent_id: NodeId,
    expected_children: &[NodeId],
    deferred_cleanup: &mut DisposalBatch,
) -> Result<(), NodeError> {
    let current = collect_current_children(applier, parent_id);
    if current.as_slice() == expected_children {
        // An unchanged child list is the parent's own: a child that tracks its
        // parent already names it.
        settle_kept_children(applier, parent_id);
        return Ok(());
    }
    note_attached(parent_id, &current, expected_children);
    release_missing_children(
        applier,
        parent_id,
        &current,
        expected_children,
        deferred_cleanup,
    )?;
    take_children(applier, parent_id, expected_children);
    Ok(())
}

// Tells the children of `current` that `expected` leaves out that they left,
// the last first. Their parent's list drops them as it takes `expected` whole.
fn release_missing_children(
    applier: &mut dyn Applier,
    parent_id: NodeId,
    current: &[NodeId],
    expected: &[NodeId],
    deferred_cleanup: &mut DisposalBatch,
) -> Result<(), NodeError> {
    let (current, expected) = without_equal_ends(current, expected);
    if current.is_empty() {
        return Ok(());
    }
    // A page of fresh nodes can lie wholly above or below the old page.
    // Only overlapping ranges need a list for the membership checks.
    let mut candidates = ChildList::new();
    if !separate_ranges(current, expected) {
        candidates.extend_from_slice(expected);
        candidates.sort_unstable();
    }
    for &child_id in current.iter().rev() {
        if candidates.binary_search(&child_id).is_err() {
            note_structural("detach", parent_id, child_id);
            release_child(applier, parent_id, child_id)?;
            defer_child_cleanup(applier, child_id, deferred_cleanup);
        }
    }
    Ok(())
}

fn separate_ranges(a: &[NodeId], b: &[NodeId]) -> bool {
    let (lower, higher) = if a.first() < b.first() {
        (a, b)
    } else {
        (b, a)
    };
    lower
        .iter()
        .max()
        .is_none_or(|last| higher.iter().all(|id| id > last))
}

// Both lists without the children that they start and end with alike.
fn without_equal_ends<'a>(a: &'a [NodeId], b: &'a [NodeId]) -> (&'a [NodeId], &'a [NodeId]) {
    let alike = |(a, b): &(&NodeId, &NodeId)| a == b;
    let start = a.iter().zip(b).take_while(alike).count();
    let (a, b) = (&a[start..], &b[start..]);
    let end = a.iter().rev().zip(b.iter().rev()).take_while(alike).count();
    (&a[..a.len() - end], &b[..b.len() - end])
}

/// Makes `parent_id`'s children `expected_children`, or, for `None`, finishes
/// a parent that kept the ones it held.
pub(crate) fn sync_or_settle_children(
    applier: &mut dyn Applier,
    parent_id: NodeId,
    expected_children: Option<&[NodeId]>,
    deferred_cleanup: &mut DisposalBatch,
) -> Result<(), NodeError> {
    if applier
        .get_mut(parent_id)
        .is_ok_and(|parent| parent.keeps_own_children())
    {
        return Ok(());
    }
    match expected_children {
        Some(expected_children) => {
            sync_children(applier, parent_id, expected_children, deferred_cleanup)
        }
        None => {
            settle_kept_children(applier, parent_id);
            Ok(())
        }
    }
}

/// Finishes a parent whose children stayed as they were: its own layout dirt,
/// which it may have taken while it composed, reaches its ancestors.
fn settle_kept_children(applier: &mut dyn Applier, parent_id: NodeId) {
    debug_assert!(
        collect_current_children(applier, parent_id)
            .iter()
            .all(|&child_id| applier
                .get_mut(child_id)
                .map_or(true, |node| node.parent().is_none_or(|p| p == parent_id))),
        "the children a parent holds must name no other parent"
    );
    if applier
        .get_mut(parent_id)
        .is_ok_and(|node| node.layout_dirty())
    {
        DirtyBubble::LAYOUT.apply_to_ancestors(applier, parent_id);
    }
}

// Notes each of `children` that `held` does not list.
fn note_attached(parent_id: NodeId, held: &[NodeId], children: &[NodeId]) {
    if crate::DIAGNOSTICS.structural_diag.is_set() {
        for &child_id in children.iter().filter(|child_id| !held.contains(child_id)) {
            note_structural("attach", parent_id, child_id);
        }
    }
}

#[expect(clippy::print_stderr, reason = "CRANPOSE_STRUCTURAL_DIAG asks for it")]
fn note_structural(reason: &str, parent_id: NodeId, child_id: NodeId) {
    if crate::DIAGNOSTICS.structural_diag.is_set() {
        eprintln!("[structural] {reason} parent={parent_id} child={child_id}");
    }
}

#[expect(clippy::print_stderr, reason = "CRANPOSE_STRUCTURAL_DIAG asks for it")]
pub(crate) fn note_structural_move(parent_id: NodeId, from_index: usize, to_index: usize) {
    if crate::DIAGNOSTICS.structural_diag.is_set() {
        eprintln!("[structural] move parent={parent_id} from={from_index} to={to_index}");
    }
}
