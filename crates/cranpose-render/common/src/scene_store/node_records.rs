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
const OWNED_LEAF_BIT: u32 = 1 << 30;
const VALUE_MASK: u32 = !(QUEUED_RELEASE_BIT | OWNED_LEAF_BIT);
const OWNED_PARENT_BITS: u32 = 20;
const OWNED_PARENT_MASK: u32 = (1 << OWNED_PARENT_BITS) - 1;
const OWNED_PARENT_LIMIT: usize = 1 << OWNED_PARENT_BITS;
const OWNED_SLOT_LIMIT: usize = 1 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LookupTarget {
    Record(RecordId),
    Owned { parent: RecordId, slot: u32 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReleaseQueue {
    Idle,
    Queued,
}

impl ReleaseQueue {
    fn is_queued(self) -> bool {
        self == Self::Queued
    }
}

#[derive(Clone, Copy)]
enum ReleaseMatch {
    Record(RecordId),
    Owned(RecordId),
}

impl ReleaseMatch {
    fn matches(self, slot: NodeSlot) -> Option<ReleaseQueue> {
        match (self, slot) {
            (
                Self::Record(expected),
                NodeSlot::Live {
                    record: current,
                    queued_release,
                },
            )
            | (
                Self::Owned(expected),
                NodeSlot::Owned {
                    parent: current,
                    queued_release,
                    ..
                },
            ) if current == expected => Some(if queued_release {
                ReleaseQueue::Queued
            } else {
                ReleaseQueue::Idle
            }),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct CompactSlot(u32);

impl CompactSlot {
    const EMPTY: Self = Self(0);
    const RELEASED: Self = Self(1);
    const OVERFLOW: Self = Self(2);

    fn live(record: RecordId, release: ReleaseQueue) -> Self {
        let index = u32::try_from(record.index())
            .ok()
            .and_then(|index| index.checked_add(3))
            .filter(|&encoded| encoded < OWNED_LEAF_BIT)
            .expect("node record index exceeds compact slot range");
        Self(
            index
                | if release.is_queued() {
                    QUEUED_RELEASE_BIT
                } else {
                    0
                },
        )
    }

    fn owned(parent: RecordId, slot: u32, release: ReleaseQueue) -> Option<Self> {
        let parent_row = parent.index();
        let slot_index = slot as usize;
        if parent_row >= OWNED_PARENT_LIMIT || slot_index >= OWNED_SLOT_LIMIT {
            return None;
        }
        let parent_bits = u32::try_from(parent_row).ok()?;
        let bits = OWNED_LEAF_BIT
            | (slot << OWNED_PARENT_BITS)
            | parent_bits
            | if release.is_queued() {
                QUEUED_RELEASE_BIT
            } else {
                0
            };
        Some(Self(bits))
    }

    #[inline]
    fn is_overflow(self) -> bool {
        self.0 == Self::OVERFLOW.0
    }

    // Where the node of this slot is drawn, whatever its release waits for.
    #[inline]
    fn target(self) -> Option<LookupTarget> {
        let value = self.0 & VALUE_MASK;
        if self.0 & OWNED_LEAF_BIT == 0 {
            let row = value.checked_sub(3)?;
            RecordId::from_index(row as usize).map(LookupTarget::Record)
        } else {
            let parent = RecordId::from_index((value & OWNED_PARENT_MASK) as usize)?;
            let slot = value >> OWNED_PARENT_BITS;
            Some(LookupTarget::Owned { parent, slot })
        }
    }

    fn decode(self) -> Option<NodeSlot> {
        if (self.0 & OWNED_LEAF_BIT) != 0 {
            let queued_release = (self.0 & QUEUED_RELEASE_BIT) != 0;
            let parent_row = (self.0 & OWNED_PARENT_MASK) as usize;
            let slot = (self.0 & VALUE_MASK) >> OWNED_PARENT_BITS;
            let parent =
                RecordId::from_index(parent_row).expect("compact slot holds a valid parent");
            return Some(NodeSlot::Owned {
                parent,
                slot,
                queued_release,
            });
        }
        match self.0 {
            0 | 2 => None,
            1 => Some(NodeSlot::Released),
            bits => {
                let queued_release = (bits & QUEUED_RELEASE_BIT) != 0;
                let row = ((bits & VALUE_MASK) - 3) as usize;
                let record = RecordId::from_index(row).expect("compact slot holds a valid record");
                Some(NodeSlot::Live {
                    record,
                    queued_release,
                })
            }
        }
    }
}

#[derive(Clone, Copy)]
enum NodeSlot {
    Live {
        record: RecordId,
        queued_release: bool,
    },
    Owned {
        parent: RecordId,
        slot: u32,
        queued_release: bool,
    },
    Released,
}

impl NodeSlot {
    fn is_queued_release(self) -> bool {
        match self {
            Self::Live { queued_release, .. } | Self::Owned { queued_release, .. } => {
                queued_release
            }
            Self::Released => true,
        }
    }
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
        match self.slot(node) {
            Some(LookupTarget::Record(record)) => Some(record),
            Some(LookupTarget::Owned { .. }) | None => None,
        }
    }

    #[inline]
    pub(super) fn slot(&self, node: NodeId) -> Option<LookupTarget> {
        match self.dense.get(node.0) {
            Some(compact) if !compact.is_overflow() => compact.target(),
            _ => self.overflow_target(node),
        }
    }

    #[cold]
    #[inline(never)]
    fn overflow_target(&self, node: NodeId) -> Option<LookupTarget> {
        match self.overflow_slot(node)? {
            NodeSlot::Live { record, .. } => Some(LookupTarget::Record(record)),
            NodeSlot::Owned { parent, slot, .. } => Some(LookupTarget::Owned { parent, slot }),
            NodeSlot::Released => None,
        }
    }

    pub(super) fn is_live(&self, node: NodeId) -> bool {
        self.slot(node).is_some()
    }

    pub(super) fn enable_release_tracking(&mut self) {
        self.track_released = true;
    }

    #[cold]
    #[inline(never)]
    fn claim_overflow(&mut self, slot_value: NodeSlot, node: NodeId) {
        self.overflow
            .get_or_insert_default()
            .entry(node)
            .and_modify(|slot| {
                let queued_release = slot.is_queued_release();
                *slot = match slot_value {
                    NodeSlot::Live { record, .. } => NodeSlot::Live {
                        record,
                        queued_release,
                    },
                    NodeSlot::Owned { parent, slot, .. } => NodeSlot::Owned {
                        parent,
                        slot,
                        queued_release,
                    },
                    NodeSlot::Released => NodeSlot::Released,
                };
            })
            .or_insert(slot_value);
    }

    #[cold]
    #[inline(never)]
    fn take_overflow_queued(&mut self, node: NodeId) -> bool {
        self.overflow
            .as_deref_mut()
            .and_then(|map| map.remove(&node))
            .is_some_and(NodeSlot::is_queued_release)
    }

    fn prepare_dense_slot(&mut self, node: NodeId) -> ReleaseQueue {
        if node.0 >= self.dense.len() {
            self.dense.resize(node.0 + 1, CompactSlot::EMPTY);
        }
        let current = self.dense[node.0];
        let queued = if current.is_overflow() {
            self.take_overflow_queued(node)
        } else {
            current.decode().is_some_and(NodeSlot::is_queued_release)
        };
        if queued {
            ReleaseQueue::Queued
        } else {
            ReleaseQueue::Idle
        }
    }

    // Notes that `record`, of kind `kind`, draws for `node`.
    pub(super) fn claim(&mut self, record: RecordId, kind: RecordKind, node: Option<NodeId>) {
        let Some(node) = own_node(kind, node) else {
            return;
        };
        if node.0 < DENSE_NODE_LIMIT {
            let release = self.prepare_dense_slot(node);
            self.dense[node.0] = CompactSlot::live(record, release);
            return;
        }
        self.claim_overflow(
            NodeSlot::Live {
                record,
                queued_release: false,
            },
            node,
        );
    }

    // Notes that `parent` owns `node` as an inline leaf at `slot`.
    pub(super) fn claim_owned(&mut self, parent: RecordId, slot: u32, node: NodeId) {
        if node.0 < DENSE_NODE_LIMIT {
            let release = self.prepare_dense_slot(node);
            if let Some(compact) = CompactSlot::owned(parent, slot, release) {
                self.dense[node.0] = compact;
                return;
            }
            self.dense[node.0] = CompactSlot::OVERFLOW;
            self.claim_overflow(
                NodeSlot::Owned {
                    parent,
                    slot,
                    queued_release: release.is_queued(),
                },
                node,
            );
            return;
        }
        self.claim_overflow(
            NodeSlot::Owned {
                parent,
                slot,
                queued_release: false,
            },
            node,
        );
    }

    #[cold]
    #[inline(never)]
    fn finish_overflow_release(&mut self, node: NodeId, release: ReleaseQueue) {
        let Some(overflow) = self.overflow.as_deref_mut() else {
            return;
        };
        if self.track_released {
            if let Some(slot) = overflow.get_mut(&node) {
                *slot = NodeSlot::Released;
            }
            if !release.is_queued() {
                self.released.push(node);
            }
        } else {
            overflow.remove(&node);
            if node.0 < self.dense.len() && self.dense[node.0].is_overflow() {
                self.dense[node.0] = CompactSlot::EMPTY;
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn release_overflow(&mut self, expected: ReleaseMatch, node: NodeId) {
        let Some(slot) = self.overflow_slot(node) else {
            return;
        };
        if let Some(release) = expected.matches(slot) {
            self.finish_overflow_release(node, release);
        }
    }

    fn release_matching(&mut self, expected: ReleaseMatch, node: NodeId) {
        if node.0 < DENSE_NODE_LIMIT {
            let Some(slot) = self.dense.get_mut(node.0) else {
                return;
            };
            if slot.is_overflow() {
                self.release_overflow(expected, node);
                return;
            }
            let Some(release) = slot.decode().and_then(|decoded| expected.matches(decoded)) else {
                return;
            };
            if self.track_released {
                *slot = CompactSlot::RELEASED;
                if !release.is_queued() {
                    self.released.push(node);
                }
            } else {
                *slot = CompactSlot::EMPTY;
            }
            return;
        }
        self.release_overflow(expected, node);
    }

    // Notes that `record`, of kind `kind`, no longer draws for `node`. A
    // record or owned leaf the node took since stays its location.
    pub(super) fn release(&mut self, record: RecordId, kind: RecordKind, node: Option<NodeId>) {
        let Some(node) = own_node(kind, node) else {
            return;
        };
        self.release_matching(ReleaseMatch::Record(record), node);
    }

    // Notes that `parent` no longer owns `node` as an inline leaf. A record or
    // another parent the node took since stays its location.
    pub(super) fn release_owned(&mut self, parent: RecordId, node: NodeId) {
        self.release_matching(ReleaseMatch::Owned(parent), node);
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
            let queued_release = match *slot {
                NodeSlot::Live { queued_release, .. } | NodeSlot::Owned { queued_release, .. } => {
                    queued_release
                }
                NodeSlot::Released => continue,
            };
            *slot = NodeSlot::Released;
            if !queued_release {
                self.released.push(node);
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
            if slot.is_overflow() {
                continue;
            }
            let queued_release = match slot.decode() {
                Some(
                    NodeSlot::Live { queued_release, .. } | NodeSlot::Owned { queued_release, .. },
                ) => queued_release,
                Some(NodeSlot::Released) | None => continue,
            };
            *slot = CompactSlot::RELEASED;
            if !queued_release {
                self.released.push(NodeId(index));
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
        dense: &mut [CompactSlot],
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
                    if let Some(slot) = dense.get_mut(node.0)
                        && slot.is_overflow()
                    {
                        *slot = CompactSlot::EMPTY;
                    }
                    out.push(node);
                    false
                } else {
                    true
                }
            }
            Some(
                NodeSlot::Live { queued_release, .. } | NodeSlot::Owned { queued_release, .. },
            ) => {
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
                if slot.is_overflow() {
                    return Self::retain_overflow(overflow, dense, node, &mut is_live, out);
                }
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
                        *slot = CompactSlot::live(record, ReleaseQueue::Idle);
                        false
                    }
                    Some(NodeSlot::Owned {
                        parent,
                        slot: leaf_slot,
                        ..
                    }) => {
                        *slot = CompactSlot::owned(parent, leaf_slot, ReleaseQueue::Idle)
                            .expect("compact owned slot stays in range");
                        false
                    }
                    None => false,
                }
            } else {
                Self::retain_overflow(overflow, dense, node, &mut is_live, out)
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
