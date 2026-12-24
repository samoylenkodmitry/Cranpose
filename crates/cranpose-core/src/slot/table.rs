use super::{
    AnchorRegistry, DeferredDrop, GroupRecord, GroupSideData, MovableIndex, NodeRecord,
    PayloadAnchorRegistry, SlotLifecycleCoordinator, SlotWriteSessionState,
    debug::SlotTableDiagnostics, payload_store::PayloadStore, runs::RunList,
};
use crate::collections::growth_slack::GrowthSlack;

pub(in crate::slot) mod insert_run;
mod metadata;
pub(in crate::slot) mod mutation;
mod spare_tails;
mod values;

pub(crate) use spare_tails::{LongTailFrames, SpareTails};
#[cfg(test)]
pub(crate) use values::ValueSlotError;

// A table's number, which no other table of its thread takes: maps key
// hosts by it and a value slot names its table by it, so a table made where
// a dropped one lay is not taken for it, and the maps' order does not follow
// the heap's layout.
struct SlotStorageIdentity(usize);

impl SlotStorageIdentity {
    fn new() -> Self {
        crate::thread_state::cells(|cells| {
            let id = cells.next_slot_storage_id.get();
            cells.next_slot_storage_id.set(id + 1);
            Self(id)
        })
    }

    fn id(&self) -> usize {
        self.0
    }
}

pub(crate) struct SlotWriteSession<'a> {
    pub(super) table: &'a mut SlotTable,
    pub(in crate::slot) lifecycle: &'a mut SlotLifecycleCoordinator,
    pub(in crate::slot) state: &'a mut SlotWriteSessionState,
}

/// Storage for the groups, remembered values and nodes that one composition produced.
pub struct SlotTable {
    storage_id: SlotStorageIdentity,
    pub(super) groups: Vec<GroupRecord>,
    pub(super) explicit_keys: super::ExplicitKeyMap,
    pub(super) group_side: GroupSideData,
    pub(super) source_interner: super::types::NodeSourceInterner,
    pub(super) payloads: PayloadStore,
    pub(super) nodes: RunList<NodeRecord>,
    pub(super) anchors: AnchorRegistry,
    pub(super) payload_anchors: PayloadAnchorRegistry,
    pub(super) movables: MovableIndex,
    pub(super) diagnostics: SlotTableDiagnostics,
    stale_group_indexes: metadata::StaleGroupIndexes,
    insert_run: insert_run::InsertRun,
    next_group_generation: u32,
}

impl SlotTable {
    /// Creates an empty table.
    pub fn new() -> Self {
        Self {
            storage_id: SlotStorageIdentity::new(),
            groups: Vec::new(),
            explicit_keys: super::ExplicitKeyMap::default(),
            group_side: GroupSideData::default(),
            source_interner: super::types::NodeSourceInterner::default(),
            payloads: PayloadStore::default(),
            nodes: RunList::default(),
            anchors: AnchorRegistry::new(),
            payload_anchors: PayloadAnchorRegistry::new(),
            movables: MovableIndex::default(),
            diagnostics: Default::default(),
            stale_group_indexes: metadata::StaleGroupIndexes::default(),
            insert_run: insert_run::InsertRun::None,
            next_group_generation: 1,
        }
    }

    pub(crate) fn write_session<'a>(
        &'a mut self,
        lifecycle: &'a mut SlotLifecycleCoordinator,
        state: &'a mut SlotWriteSessionState,
    ) -> SlotWriteSession<'a> {
        SlotWriteSession {
            table: self,
            lifecycle,
            state,
        }
    }

    pub(crate) fn storage_id(&self) -> usize {
        self.storage_id.id()
    }

    #[cfg(test)]
    pub(in crate::slot) fn set_next_group_generation_for_test(&mut self, generation: u32) {
        self.next_group_generation = generation;
    }

    #[cfg(test)]
    pub(in crate::slot) fn set_next_group_anchor_for_test(&mut self, next_anchor: usize) {
        self.anchors.set_next_anchor_for_test(next_anchor);
    }

    #[cfg(test)]
    pub(in crate::slot) fn set_next_payload_anchor_for_test(&mut self, next_anchor: usize) {
        self.payload_anchors.set_next_id_for_test(next_anchor);
    }

    pub(crate) fn compact_storage(&mut self) {
        self.groups.shrink_to_fit();
        self.explicit_keys.shrink_to_fit();
        self.group_side.shrink_to_fit();
        self.source_interner.shrink_to_fit();
        self.payloads.compact(&mut self.groups);
        self.pack_nodes();
        self.nodes.shrink_to_fit();
        self.anchors.shrink_to_fit();
        self.payload_anchors.shrink_to_fit();
        self.movables.shrink_to_fit();
    }

    pub(crate) fn storage_capacity(&self) -> usize {
        self.groups.capacity() + self.payloads.capacity() + self.nodes.capacity()
    }

    pub(crate) fn trim_growth_slack(&mut self) {
        self.groups.trim_growth_slack();
        self.payloads.trim_growth_slack();
        self.nodes.trim_growth_slack();
        self.anchors.trim_growth_slack();
        self.payload_anchors.trim_growth_slack();
    }

    // Ends a pass: once more places than entries are vacant in a list of
    // what the groups own, the runs move together.
    #[inline]
    pub(super) fn pack_after_pass(&mut self) {
        if self.payloads.has_vacant_places() | self.nodes.has_vacant_places() {
            self.pack_lists_that_pay();
        }
    }

    #[cold]
    #[inline(never)]
    fn pack_lists_that_pay(&mut self) {
        if self.payloads.ends_pass(self.groups.len()) {
            self.payloads.pack(&mut self.groups);
        }
        if self.nodes.ends_pass(self.groups.len()) {
            self.pack_nodes();
        }
    }

    fn pack_nodes(&mut self) {
        let side = &self.group_side;
        self.nodes.pack(&mut self.groups, |group| {
            let len = side.node_len(group);
            (&mut group.node_start, len)
        });
    }

    pub(crate) fn take_effect_drops(&mut self) -> Vec<DeferredDrop> {
        self.payloads.take_effect_drops(payload_runs(&self.groups))
    }

    pub(crate) fn take_all_drops(&mut self) -> Vec<DeferredDrop> {
        let mut drops = Vec::with_capacity(self.payloads.len());
        self.payloads
            .drain_rev_drops(payload_runs(&self.groups), |drop| drops.push(drop));
        self.groups.clear();
        self.explicit_keys.clear();
        self.group_side.clear();
        self.source_interner.clear();
        self.stale_group_indexes = metadata::StaleGroupIndexes::default();
        self.nodes.clear();
        self.anchors.clear();
        self.payload_anchors.clear();
        self.movables.clear();
        drops
    }
}

// The runs of remembered values, in the order in which the composition made
// them.
fn payload_runs(groups: &[GroupRecord]) -> impl DoubleEndedIterator<Item = (u32, u32)> + '_ {
    groups
        .iter()
        .map(|group| (group.payload_start, group.payload_len))
}

impl Default for SlotTable {
    fn default() -> Self {
        Self::new()
    }
}
