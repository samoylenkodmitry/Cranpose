use std::{any::Any, rc::Rc};

use super::{DetachedSubtree, SlotLifecycleDebugStats, SlotTable};

pub(crate) enum DeferredDrop {
    Boxed(Box<dyn Any>),
    Owned(Rc<dyn Any>),
}

impl DeferredDrop {
    pub(crate) fn payload(value: Box<dyn Any>) -> Self {
        Self::Boxed(value)
    }

    pub(crate) fn owned(value: Rc<dyn Any>) -> Self {
        Self::Owned(value)
    }

    pub(crate) fn dispose(self) {
        match self {
            Self::Boxed(value) => drop(value),
            Self::Owned(value) => drop(value),
        }
    }
}

// The values that leave, in the order in which the composition remembered
// them. The last one goes first, as in Compose: what a value was remembered
// after is still there when the value goes.
#[derive(Default)]
pub(crate) struct SlotLifecycleCoordinator {
    pending_drops: Vec<DeferredDrop>,
}

impl SlotLifecycleCoordinator {
    pub(crate) fn queue_drop(&mut self, drop: DeferredDrop) {
        self.pending_drops.push(drop);
    }

    pub(crate) fn queue_drops(&mut self, drops: impl IntoIterator<Item = DeferredDrop>) {
        self.pending_drops.extend(drops);
    }

    pub(crate) fn append(&mut self, other: &mut Self) {
        self.pending_drops.append(&mut other.pending_drops);
    }

    pub(crate) fn queue_subtree_disposal(&mut self, subtree: DetachedSubtree) {
        self.pending_drops.extend(subtree.into_payload_drops());
    }

    pub(crate) fn queue_subtree_disposal_in_place(&mut self, subtree: &mut DetachedSubtree) {
        self.pending_drops.extend(subtree.drain_payload_drops());
    }

    pub(crate) fn pop_pending_drop(&mut self) -> Option<DeferredDrop> {
        self.pending_drops.pop()
    }

    pub(crate) fn flush_pending_drops(&mut self) {
        while let Some(drop) = self.pop_pending_drop() {
            drop.dispose();
        }
    }

    pub(crate) fn compact_storage(&mut self) {
        if self.pending_drops.is_empty() {
            self.pending_drops.shrink_to_fit();
        }
    }

    pub(crate) fn pending_drops_len(&self) -> usize {
        self.pending_drops.len()
    }

    pub(crate) fn pending_drops_capacity(&self) -> usize {
        self.pending_drops.capacity()
    }

    pub(crate) fn debug_stats(&self) -> SlotLifecycleDebugStats {
        SlotLifecycleDebugStats {
            pending_drop_count: self.pending_drops_len(),
            pending_drop_capacity: self.pending_drops_capacity(),
        }
    }

    pub(crate) fn dispose_slot_table(&mut self, table: &mut SlotTable) {
        self.flush_pending_drops();
        let drops = table.take_all_drops();
        self.pending_drops.extend(drops);
        self.flush_pending_drops();
    }
}
