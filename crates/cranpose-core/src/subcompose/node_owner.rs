// Ownership state and validated transitions for nodes tracked by `SubcomposeState`.
//
// Each tracked `NodeId` has at most one `NodeOwner` entry in `NodeOwnerMap`,
// and every ownership mutation runs through a transition method here.

use std::fmt;

use super::SlotId;
use crate::{NodeId, collections::map::HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeOwner {
    Active(SlotId),
    Claimed(SlotId),
    Reusable(SlotId),
    Precomposed(SlotId),
}

impl NodeOwner {
    pub(super) fn slot(self) -> SlotId {
        match self {
            Self::Active(slot)
            | Self::Claimed(slot)
            | Self::Reusable(slot)
            | Self::Precomposed(slot) => slot,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PoolReactivation {
    Standard,
    Exact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotReuseStatus {
    Fresh,
    Reused,
}

impl SlotReuseStatus {
    pub(super) fn as_bool(self) -> bool {
        matches!(self, Self::Reused)
    }
}

#[derive(Default)]
pub(super) struct NodeOwnerMap {
    entries: HashMap<NodeId, NodeOwner>,
}

impl fmt::Debug for NodeOwnerMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.entries.fmt(f)
    }
}

impl NodeOwnerMap {
    #[inline]
    pub(super) fn active_slot(&self, node_id: NodeId) -> Option<SlotId> {
        match self.entries.get(&node_id) {
            Some(&NodeOwner::Active(slot)) => Some(slot),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn is_reusable_in(&self, node_id: NodeId, slot_id: SlotId) -> bool {
        self.entries.get(&node_id) == Some(&NodeOwner::Reusable(slot_id))
    }

    #[inline]
    pub(super) fn set_active_in_place(&mut self, node_id: NodeId, slot_id: SlotId) {
        if let Some(owner) = self.entries.get_mut(&node_id) {
            *owner = NodeOwner::Active(slot_id);
        }
    }

    #[inline]
    pub(super) fn replace_owner(&mut self, node_id: NodeId, next: NodeOwner) -> Option<NodeOwner> {
        self.entries.insert(node_id, next)
    }

    #[inline]
    pub(super) fn remove_owned(&mut self, node_id: NodeId, slot_id: SlotId) -> Option<NodeOwner> {
        let previous = self.entries.remove(&node_id);
        debug_assert!(
            previous.is_none_or(|owner| owner.slot() == slot_id),
            "slot {slot_id:?} held node {node_id:?} owned by {previous:?}",
        );
        previous
    }

    #[inline]
    pub(super) fn transition_active_to_reusable(&mut self, node_id: NodeId, slot_id: SlotId) {
        let previous = self.entries.insert(node_id, NodeOwner::Reusable(slot_id));
        debug_assert_eq!(
            previous,
            Some(NodeOwner::Active(slot_id)),
            "active slot {slot_id:?} recycled node {node_id:?} with unexpected owner {previous:?}",
        );
        let _: Option<NodeOwner> = previous;
    }

    #[inline]
    pub(super) fn transition_reusable(
        &mut self,
        node_id: NodeId,
        old_slot: SlotId,
        next: NodeOwner,
    ) {
        debug_assert!(
            matches!(next, NodeOwner::Active(_) | NodeOwner::Claimed(_)),
            "reusable node {node_id:?} claimed into unexpected owner {next:?}",
        );
        let previous = self.entries.insert(node_id, next);
        debug_assert_eq!(
            previous,
            Some(NodeOwner::Reusable(old_slot)),
            "pooled node {node_id:?} moved from {old_slot:?} had unexpected owner {previous:?}",
        );
        let _: Option<NodeOwner> = previous;
    }

    #[inline]
    pub(super) fn take_reusable(&mut self, node_id: NodeId, slot_id: SlotId) -> bool {
        let is_owned = self.is_reusable_in(node_id, slot_id);
        debug_assert!(
            is_owned,
            "pool entry ({slot_id:?}, {node_id:?}) must match NodeOwner::Reusable",
        );
        if is_owned {
            self.entries.remove(&node_id);
        }
        is_owned
    }

    #[inline]
    pub(super) fn take_precomposed(&mut self, node_id: NodeId, slot_id: SlotId) {
        let previous = self.entries.remove(&node_id);
        debug_assert_eq!(
            previous,
            Some(NodeOwner::Precomposed(slot_id)),
            "precomposed node {node_id:?} drained from {slot_id:?} had unexpected owner {previous:?}",
        );
        let _: Option<NodeOwner> = previous;
    }
}
