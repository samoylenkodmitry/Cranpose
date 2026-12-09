// The record each layout node draws through, its layer or its leaf, kept by
// the store's inserts, removals and kind changes: a reader finds the record
// of a node without a walk over the records.

use std::mem::size_of;

use cranpose_core::{
    NodeId, RecordId,
    collections::{growth_slack::GrowthSlack, map::HashMap},
};

use super::RecordKind;

#[derive(Clone, Default)]
pub(super) struct NodeRecords {
    records: HashMap<NodeId, RecordId>,
    track_released: bool,
    released: Vec<NodeId>,
}

impl NodeRecords {
    pub(super) fn get(&self, node: NodeId) -> Option<RecordId> {
        self.records.get(&node).copied()
    }

    pub(super) fn enable_release_tracking(&mut self) {
        self.track_released = true;
    }

    // Notes that `record`, of kind `kind`, draws for `node`.
    pub(super) fn claim(&mut self, record: RecordId, kind: RecordKind, node: Option<NodeId>) {
        if let Some(node) = own_node(kind, node) {
            self.records.insert(node, record);
        }
    }

    // Notes that `record`, of kind `kind`, no longer draws for `node`. A
    // record the node took since stays its record.
    pub(super) fn release(&mut self, record: RecordId, kind: RecordKind, node: Option<NodeId>) {
        if let Some(node) = own_node(kind, node)
            && self.records.get(&node) == Some(&record)
        {
            self.records.remove(&node);
            if self.track_released && kind == RecordKind::Layer {
                self.released.push(node);
            }
        }
    }

    pub(super) fn clear(&mut self) {
        if self.track_released {
            self.released.extend(self.records.keys().copied());
        }
        self.records.clear();
    }

    // Appends sorted, deduplicated layer nodes that left the store and are no
    // longer live according to `is_live`. Still-live detached nodes remain
    // queued until they either re-enter the store or unmount.
    pub(super) fn take_unmounted(
        &mut self,
        mut is_live: impl FnMut(NodeId) -> bool,
        out: &mut Vec<NodeId>,
    ) {
        if self.released.is_empty() {
            return;
        }
        if self.released.len() > 1 {
            self.released.sort_unstable();
            self.released.dedup();
        }
        let records = &self.records;
        self.released.retain(|&node| {
            if !is_live(node) {
                out.push(node);
                return false;
            }
            !records.contains_key(&node)
        });
        if out.len() > 1 {
            out.sort_unstable();
            out.dedup();
        }
    }

    // Makes room for `more` records more.
    pub(super) fn reserve(&mut self, more: usize) {
        self.records.reserve(more);
    }

    pub(super) fn trim_growth_slack(&mut self) {
        self.records.trim_growth_slack();
    }

    pub(super) fn heap_bytes(&self) -> usize {
        // A table keeps one control byte beside each slot.
        self.records.capacity() * (size_of::<(NodeId, RecordId)>() + 1)
    }
}

// The node a record of `kind` draws for as that node's own record: a wrapper
// or a draw group of a node is not.
fn own_node(kind: RecordKind, node: Option<NodeId>) -> Option<NodeId> {
    match kind {
        RecordKind::Layer | RecordKind::Leaf => node,
        RecordKind::Wrapper | RecordKind::DrawGroup => None,
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "layer release tracking lives beside NodeRecords to keep store.rs concise"
)]
impl super::SceneStore {
    pub(crate) fn track_released_layers(&mut self) {
        self.node_records.enable_release_tracking();
    }

    pub(crate) fn take_unmounted_layers(
        &mut self,
        is_live: impl FnMut(NodeId) -> bool,
        out: &mut Vec<NodeId>,
    ) {
        self.node_records.take_unmounted(is_live, out);
    }
}
