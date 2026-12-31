mod anchors;
mod branch_folds;
mod checked;
mod chunked_slots;
mod debug;
mod dense_id_map;
mod detach;
mod generational_registry;
mod groups;
mod introspection;
mod lifecycle;
mod movable;
mod node_source_interner;
mod nodes;
mod payload;
mod payload_anchors;
mod payload_slab;
mod payload_store;
mod ranges;
mod root_before;
mod runs;
mod scopes;
mod small_u64_map;
mod table;
mod types;
mod validate;
mod writer;
pub(crate) use writer::{FinalizedPassLeftovers, FoundNodeRecord};

#[cfg(test)]
mod tests;

pub(crate) use anchors::AnchorRegistry;
#[cfg(any(test, debug_assertions))]
pub(crate) use anchors::AnchorState;
pub(crate) use branch_folds::{BranchFolds, FoldToken};
pub(crate) use checked::checked_usize_to_u32;
pub(in crate::slot) use checked::{CheckedU32Delta, checked_u32_delta, checked_usize_to_i64};
pub(crate) use debug::SlotLifecycleDebugStats;
#[cfg(any(test, feature = "leak-debug"))]
pub use debug::SlotTableMutationDebugStats;
pub use debug::{
    SlotDebugAnchor, SlotDebugEntry, SlotDebugEntryKind, SlotDebugGroup, SlotDebugScope,
    SlotDebugSnapshot, SlotRetentionDebugStats, SlotTableDebugStats, SlotTableLocalDebugStats,
};
pub(crate) use detach::{
    PendingNodeDisposal, dispose_fresh_subtree_roots, dispose_pending_node_now,
    dispose_remaining_roots,
};
use groups::{DetachedGroup, ExplicitKeyMap, GroupRecord, GroupSideData, LARGE_NODE_LEN_SENTINEL};
pub(crate) use lifecycle::{DeferredDrop, SlotLifecycleCoordinator};
pub(crate) use movable::{
    MOVABLE_PLACEHOLDER_STATIC_KEY, MOVABLE_STATIC_KEY, MovableAttachment, MovableIndex,
};
pub(crate) use payload::{PayloadInit, payload_make, payload_make_owned, payload_make_slab};
#[cfg(any(test, debug_assertions))]
pub(crate) use payload_anchors::PayloadAnchorLifecycle;
pub(crate) use payload_anchors::PayloadAnchorRegistry;
pub(crate) use payload_slab::{DetachedOwned, PayloadSlabs, PayloadValue};
pub(in crate::slot) use ranges::{DirectChildRange, GroupRange, SubtreeRange};
pub(crate) use root_before::RootBefore;
pub use table::SlotTable;
#[cfg(test)]
pub(crate) use table::ValueSlotError;
pub(crate) use table::{LongTailFrames, SlotWriteSession, SpareTails};
pub(crate) use types::{
    ActiveGroupId, ActiveSubtreeRoot, BRANCH_PATH_ROOT, ChildCursor, DetachedSubtree,
    FinishGroupResult, GroupKey, GroupKeySeed, GroupStart, GroupStartKind, NodeLifecycle,
    NodeSlotUpdate, PayloadAnchor, PayloadKind, RootNodeIds, SlotPassMode, ValueSlotId,
};
use types::{
    NODE_RECORD_CHILD_GROUPS_SPILL, NODE_SOURCE_SPILL_ID, NodeRecord, PayloadRecord, PayloadType,
};
#[cfg(any(test, debug_assertions))]
pub(crate) use validate::SlotInvariantError;
#[cfg(test)]
pub(crate) use validate::SlotTreeContext;
pub(crate) use writer::SlotWriteSessionState;

#[cfg(test)]
pub(crate) fn slot_validation_diagnostics_enabled() -> bool {
    true
}

#[cfg(all(debug_assertions, not(test)))]
pub(crate) fn slot_validation_diagnostics_enabled() -> bool {
    crate::DIAGNOSTICS.validate_slots.is_set()
}
