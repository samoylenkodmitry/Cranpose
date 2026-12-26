// Ownership state for nodes tracked by `SubcomposeState`.
//
// Each tracked `NodeId` has at most one `NodeOwner` entry in
// `SubcomposeState::node_owners`, and every operation transitions that entry.

use super::SlotId;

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
