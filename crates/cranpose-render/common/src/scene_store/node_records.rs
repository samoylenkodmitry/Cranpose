// The record each layout node draws through, its layer or its leaf, kept by
// the store's inserts, removals and kind changes: a reader finds the record
// of a node without a walk over the records.

use std::mem::size_of;

use cranpose_core::{
    NodeId, RecordId,
    collections::{growth_slack::GrowthSlack, map::HashMap},
};

use super::RecordKind;

#[derive(Clone, Copy)]
enum NodeSlot {
    Live {
        record: RecordId,
        queued_release: bool,
    },
    Released,
}

#[derive(Clone, Default)]
pub(super) struct NodeRecords {
    records: HashMap<NodeId, NodeSlot>,
    track_released: bool,
    released: Vec<NodeId>,
}

impl NodeRecords {
    pub(super) fn get(&self, node: NodeId) -> Option<RecordId> {
        match self.records.get(&node) {
            Some(NodeSlot::Live { record, .. }) => Some(*record),
            Some(NodeSlot::Released) | None => None,
        }
    }

    pub(super) fn enable_release_tracking(&mut self) {
        self.track_released = true;
    }

    // Notes that `record`, of kind `kind`, draws for `node`.
    pub(super) fn claim(&mut self, record: RecordId, kind: RecordKind, node: Option<NodeId>) {
        if let Some(node) = own_node(kind, node) {
            self.records
                .entry(node)
                .and_modify(|slot| {
                    let queued_release = !matches!(
                        *slot,
                        NodeSlot::Live {
                            queued_release: false,
                            ..
                        }
                    );
                    *slot = NodeSlot::Live {
                        record,
                        queued_release,
                    };
                })
                .or_insert(NodeSlot::Live {
                    record,
                    queued_release: false,
                });
        }
    }

    // Notes that `record`, of kind `kind`, no longer draws for `node`. A
    // record the node took since stays its record.
    pub(super) fn release(&mut self, record: RecordId, kind: RecordKind, node: Option<NodeId>) {
        let Some(node) = own_node(kind, node) else {
            return;
        };
        let Some(slot) = self.records.get_mut(&node) else {
            return;
        };
        let NodeSlot::Live {
            record: current,
            queued_release,
        } = *slot
        else {
            return;
        };
        if current != record {
            return;
        }
        if self.track_released {
            *slot = NodeSlot::Released;
            if !queued_release {
                self.released.push(node);
            }
        } else {
            self.records.remove(&node);
        }
    }

    pub(super) fn clear(&mut self) {
        if !self.track_released {
            self.records.clear();
            return;
        }
        #[expect(
            clippy::iter_over_hash_type,
            reason = "take_unmounted sorts the nodes it hands out"
        )]
        for (&node, slot) in &mut self.records {
            if let NodeSlot::Live { queued_release, .. } = *slot {
                *slot = NodeSlot::Released;
                if !queued_release {
                    self.released.push(node);
                }
            }
        }
    }

    // Appends sorted, deduplicated layer nodes that left the store and are no
    // longer live according to `is_live`. Still-live detached nodes remain
    // queued once via `NodeSlot` until they either re-enter the store or
    // unmount, avoiding re-sorting `released` every frame.
    pub(super) fn take_unmounted(
        &mut self,
        mut is_live: impl FnMut(NodeId) -> bool,
        out: &mut Vec<NodeId>,
    ) {
        if self.released.is_empty() {
            return;
        }
        let had_existing = !out.is_empty();
        let records = &mut self.records;
        self.released.retain(|&node| match records.get_mut(&node) {
            Some(NodeSlot::Released) => {
                if !is_live(node) {
                    records.remove(&node);
                    out.push(node);
                    false
                } else {
                    true
                }
            }
            Some(NodeSlot::Live { queued_release, .. }) => {
                *queued_release = false;
                false
            }
            None => false,
        });
        if out.len() > 1 {
            out.sort_unstable();
            if had_existing {
                out.dedup();
            }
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
        self.records.capacity() * (size_of::<(NodeId, NodeSlot)>() + 1)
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
