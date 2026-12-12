// The record each layout node draws through, its layer or its leaf, kept by
// the store's inserts, removals and kind changes: a reader finds the record
// of a node without a walk over the records.

use std::mem::size_of;

use cranpose_core::{
    NodeId, RecordId,
    collections::{growth_slack::GrowthSlack, map::HashMap},
};

use super::RecordKind;

const DENSE_NODE_LIMIT: usize = 4 * 1024 * 1024;
const QUEUED_RELEASE_BIT: u32 = 1 << 31;
const RECORD_INDEX_MASK: u32 = !QUEUED_RELEASE_BIT;

#[derive(Clone, Copy, Default)]
struct CompactSlot(u32);

impl CompactSlot {
    const EMPTY: Self = Self(0);
    const RELEASED: Self = Self(1);

    fn live(record: RecordId, queued_release: bool) -> Self {
        let index = u32::try_from(record.index())
            .ok()
            .and_then(|index| index.checked_add(2))
            .filter(|&encoded| encoded < QUEUED_RELEASE_BIT)
            .expect("node record index exceeds compact slot range");
        Self(
            index
                | if queued_release {
                    QUEUED_RELEASE_BIT
                } else {
                    0
                },
        )
    }

    fn decode(self) -> Option<NodeSlot> {
        match self.0 {
            0 => None,
            1 => Some(NodeSlot::Released),
            bits => {
                let queued_release = (bits & QUEUED_RELEASE_BIT) != 0;
                let row = ((bits & RECORD_INDEX_MASK) - 2) as usize;
                let record = RecordId::from_index(row).expect("compact slot holds a valid record");
                Some(NodeSlot::Live {
                    record,
                    queued_release,
                })
            }
        }
    }

    fn encode(slot: Option<NodeSlot>) -> Self {
        match slot {
            None => Self::EMPTY,
            Some(NodeSlot::Released) => Self::RELEASED,
            Some(NodeSlot::Live {
                record,
                queued_release,
            }) => Self::live(record, queued_release),
        }
    }
}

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
    dense: Vec<CompactSlot>,
    overflow: Option<Box<HashMap<NodeId, NodeSlot>>>,
    track_released: bool,
    released: Vec<NodeId>,
}

impl NodeRecords {
    #[cold]
    #[inline(never)]
    fn overflow_slot(&self, node: NodeId) -> Option<NodeSlot> {
        self.overflow
            .as_deref()
            .and_then(|map| map.get(&node).copied())
    }

    pub(super) fn get(&self, node: NodeId) -> Option<RecordId> {
        let slot = if node.0 < DENSE_NODE_LIMIT {
            self.dense
                .get(node.0)
                .copied()
                .and_then(CompactSlot::decode)
        } else {
            self.overflow_slot(node)
        };
        match slot {
            Some(NodeSlot::Live { record, .. }) => Some(record),
            Some(NodeSlot::Released) | None => None,
        }
    }

    pub(super) fn enable_release_tracking(&mut self) {
        self.track_released = true;
    }

    #[cold]
    #[inline(never)]
    fn claim_overflow(&mut self, record: RecordId, node: NodeId) {
        self.overflow
            .get_or_insert_default()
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

    // Notes that `record`, of kind `kind`, draws for `node`.
    pub(super) fn claim(&mut self, record: RecordId, kind: RecordKind, node: Option<NodeId>) {
        let Some(node) = own_node(kind, node) else {
            return;
        };
        if node.0 < DENSE_NODE_LIMIT {
            if node.0 >= self.dense.len() {
                self.dense.resize(node.0 + 1, CompactSlot::EMPTY);
            }
            let queued_release = matches!(
                self.dense[node.0].decode(),
                Some(
                    NodeSlot::Released
                        | NodeSlot::Live {
                            queued_release: true,
                            ..
                        }
                )
            );
            self.dense[node.0] = CompactSlot::live(record, queued_release);
            return;
        }
        self.claim_overflow(record, node);
    }

    #[cold]
    #[inline(never)]
    fn release_overflow(&mut self, record: RecordId, node: NodeId) {
        let Some(overflow) = self.overflow.as_deref_mut() else {
            return;
        };
        let Some(slot) = overflow.get_mut(&node) else {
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
            overflow.remove(&node);
        }
    }

    // Notes that `record`, of kind `kind`, no longer draws for `node`. A
    // record the node took since stays its record.
    pub(super) fn release(&mut self, record: RecordId, kind: RecordKind, node: Option<NodeId>) {
        let Some(node) = own_node(kind, node) else {
            return;
        };
        if node.0 < DENSE_NODE_LIMIT {
            let Some(slot) = self.dense.get_mut(node.0) else {
                return;
            };
            let Some(NodeSlot::Live {
                record: current,
                queued_release,
            }) = slot.decode()
            else {
                return;
            };
            if current != record {
                return;
            }
            if self.track_released {
                *slot = CompactSlot::RELEASED;
                if !queued_release {
                    self.released.push(node);
                }
            } else {
                *slot = CompactSlot::EMPTY;
            }
            return;
        }
        self.release_overflow(record, node);
    }

    #[cold]
    #[inline(never)]
    fn clear_overflow(&mut self) {
        let Some(overflow) = self.overflow.as_deref_mut() else {
            return;
        };
        #[expect(
            clippy::iter_over_hash_type,
            reason = "take_unmounted sorts the nodes it hands out"
        )]
        for (&node, slot) in overflow {
            if let NodeSlot::Live { queued_release, .. } = *slot {
                *slot = NodeSlot::Released;
                if !queued_release {
                    self.released.push(node);
                }
            }
        }
    }

    pub(super) fn clear(&mut self) {
        if !self.track_released {
            self.dense.clear();
            if let Some(overflow) = self.overflow.as_deref_mut() {
                overflow.clear();
            }
            return;
        }
        for (index, slot) in self.dense.iter_mut().enumerate() {
            if let Some(NodeSlot::Live { queued_release, .. }) = slot.decode() {
                *slot = CompactSlot::RELEASED;
                if !queued_release {
                    self.released.push(NodeId(index));
                }
            }
        }
        if self.overflow.is_some() {
            self.clear_overflow();
        }
    }

    #[cold]
    #[inline(never)]
    fn retain_overflow(
        overflow: &mut Option<Box<HashMap<NodeId, NodeSlot>>>,
        node: NodeId,
        is_live: &mut dyn FnMut(NodeId) -> bool,
        out: &mut Vec<NodeId>,
    ) -> bool {
        let Some(records) = overflow.as_deref_mut() else {
            return false;
        };
        match records.get_mut(&node) {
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
        let dense = &mut self.dense;
        let overflow = &mut self.overflow;
        self.released.retain(|&node| {
            if node.0 < DENSE_NODE_LIMIT {
                let Some(slot) = dense.get_mut(node.0) else {
                    return false;
                };
                match slot.decode() {
                    Some(NodeSlot::Released) => {
                        if !is_live(node) {
                            *slot = CompactSlot::EMPTY;
                            out.push(node);
                            false
                        } else {
                            true
                        }
                    }
                    Some(NodeSlot::Live { record, .. }) => {
                        *slot = CompactSlot::encode(Some(NodeSlot::Live {
                            record,
                            queued_release: false,
                        }));
                        false
                    }
                    None => false,
                }
            } else {
                Self::retain_overflow(overflow, node, &mut is_live, out)
            }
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
        self.dense.reserve(more);
    }

    pub(super) fn trim_growth_slack(&mut self) {
        while matches!(self.dense.last().copied(), Some(slot) if slot.0 == 0) {
            self.dense.pop();
        }
        self.dense.trim_growth_slack();
        if let Some(overflow) = self.overflow.as_deref_mut() {
            if overflow.is_empty() {
                self.overflow = None;
            } else {
                overflow.trim_growth_slack();
            }
        }
    }

    pub(super) fn heap_bytes(&self) -> usize {
        let dense = self.dense.capacity() * size_of::<CompactSlot>();
        let overflow = self.overflow.as_deref().map_or(0, |map| {
            map.capacity() * (size_of::<(NodeId, NodeSlot)>() + 1)
        });
        dense + overflow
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
