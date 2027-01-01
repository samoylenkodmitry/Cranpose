// Detached precomposed nodes keyed by their owning slot.

use smallvec::SmallVec;

use super::SlotId;
use crate::{NodeId, collections::map::HashMap};

#[derive(Debug, Default)]
pub(super) struct PrecomposedNodes {
    by_slot: HashMap<SlotId, Vec<NodeId>>,
    count: usize,
}

impl PrecomposedNodes {
    #[inline]
    pub(super) fn count(&self) -> usize {
        self.count
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[inline]
    pub(super) fn has_slot(&self, slot_id: SlotId) -> bool {
        self.count != 0 && self.by_slot.contains_key(&slot_id)
    }

    pub(super) fn as_map(&self) -> &HashMap<SlotId, Vec<NodeId>> {
        &self.by_slot
    }

    pub(super) fn push(&mut self, slot_id: SlotId, node_id: NodeId) {
        self.by_slot.entry(slot_id).or_default().push(node_id);
        self.count += 1;
    }

    pub(super) fn remove_node(&mut self, slot_id: SlotId, node_id: NodeId) {
        if let Some(nodes) = self.by_slot.get_mut(&slot_id) {
            let before = nodes.len();
            nodes.retain(|candidate| *candidate != node_id);
            self.count = self.count.saturating_sub(before - nodes.len());
            if nodes.is_empty() {
                self.by_slot.remove(&slot_id);
            }
        }
    }

    pub(super) fn slots_matching(
        &self,
        mut predicate: impl FnMut(SlotId) -> bool,
    ) -> SmallVec<[SlotId; 4]> {
        self.by_slot
            .keys()
            .copied()
            .filter(|&slot| predicate(slot))
            .collect()
    }

    pub(super) fn take_slot(&mut self, slot_id: SlotId) -> Option<Vec<NodeId>> {
        let nodes = self.by_slot.remove(&slot_id)?;
        self.count = self.count.saturating_sub(nodes.len());
        Some(nodes)
    }
}
