use super::{DenseSlot, MemoryApplier};
use crate::{Node, NodeId};

/// A node taken out of its [`MemoryApplier`] while a reader works on it and on the rest of the
/// tree at once: the applier serves every other node meanwhile, and the lent one reads as
/// missing. Dropping it puts the node back, also when a panic unwinds through it.
pub struct LentNode<'a> {
    applier: &'a mut MemoryApplier,
    place: Place,
    // always present until `drop` puts it back
    node: Option<Box<dyn Node>>,
}

#[derive(Clone, Copy)]
enum Place {
    Dense { id: NodeId, slot: DenseSlot },
    High(NodeId),
}

impl<'a> LentNode<'a> {
    #[inline]
    pub(super) fn take(applier: &'a mut MemoryApplier, id: NodeId) -> Option<Self> {
        let (place, node) = match applier.state.stable_index.take_for_lend(id) {
            Some(slot) => {
                let Some(node) = applier.state.slabs.take_boxed_temporarily(slot) else {
                    applier.state.stable_index.restore_lent(id, slot);
                    return None;
                };
                applier.state.live_count -= 1;
                applier.state.active_dense_loans += 1;
                (Place::Dense { id, slot }, node)
            }
            None => {
                let slot = applier.state.high_ids.get_mut(&id)?;
                let node = slot.node.take()?;
                slot.lent = true;
                (Place::High(id), node)
            }
        };
        Some(Self {
            applier,
            place,
            node: Some(node),
        })
    }

    /// The lent node, and the applier that serves the other nodes while it is lent.
    #[inline]
    pub fn parts(&mut self) -> (&mut dyn Node, &mut MemoryApplier) {
        let node = self
            .node
            .as_deref_mut()
            .expect("a lent node stays in hand until it is dropped");
        (node, &mut *self.applier)
    }
}

impl Drop for LentNode<'_> {
    #[inline]
    fn drop(&mut self) {
        let Some(node) = self.node.take() else {
            return;
        };
        if let Place::Dense { id, slot } = self.place {
            self.applier.state.active_dense_loans -= 1;
            if self.applier.state.stable_index.is_lent(id)
                && self.applier.state.slabs.put_back_boxed(slot, node)
            {
                let restored = self.applier.state.stable_index.restore_lent(id, slot);
                debug_assert!(restored, "checked lent entry before restoring");
                self.applier.state.live_count += 1;
            }
            if self.applier.state.deferred_compact && self.applier.state.active_dense_loans == 0 {
                self.applier.finish_deferred_compact();
            }
            return;
        }
        put_back_high(self.applier, self.place, node);
    }
}

// Puts `node` back into the slot of its high id when it is still marked lent.
#[cold]
#[inline(never)]
fn put_back_high(applier: &mut MemoryApplier, place: Place, node: Box<dyn Node>) {
    if let Place::High(id) = place
        && let Some(slot) = applier.state.high_ids.get_mut(&id)
        && slot.lent
        && slot.node.is_none()
    {
        slot.lent = false;
        slot.node = Some(node);
    }
}

// Restores a typed node lent on the stack into its concrete `TypedSlab<N>` slot.
pub(super) struct TypedRestore<'a, N: Node + 'static> {
    applier: &'a mut MemoryApplier,
    id: NodeId,
    slot: DenseSlot,
    slab_id: u8,
    slab_index: u32,
    node: Option<N>,
}

impl<'a, N: Node + 'static> TypedRestore<'a, N> {
    #[inline]
    pub(super) fn take(
        applier: &'a mut MemoryApplier,
        id: NodeId,
        slot: DenseSlot,
        slab_id: u8,
    ) -> Option<Self> {
        let slab_index = slot.index();
        let node = applier
            .state
            .slabs
            .slab_mut::<N>(slab_id)?
            .take_slot_temporarily(slab_index)?;
        let taken = applier.state.stable_index.take_for_lend(id);
        debug_assert_eq!(taken, Some(slot), "lent slot matched indexed slot");
        applier.state.live_count -= 1;
        applier.state.active_dense_loans += 1;
        Some(Self {
            applier,
            id,
            slot,
            slab_id,
            slab_index,
            node: Some(node),
        })
    }

    #[inline]
    pub(super) fn parts(&mut self) -> (&mut N, &mut MemoryApplier) {
        let node = self
            .node
            .as_mut()
            .expect("a typed lent node stays in hand until it is dropped");
        (node, &mut *self.applier)
    }
}

impl<N: Node + 'static> Drop for TypedRestore<'_, N> {
    #[inline]
    fn drop(&mut self) {
        let Some(node) = self.node.take() else {
            return;
        };
        self.applier.state.active_dense_loans -= 1;
        if self.applier.state.stable_index.is_lent(self.id)
            && self
                .applier
                .state
                .slabs
                .slab_mut::<N>(self.slab_id)
                .is_some_and(|slab| slab.put_back_slot(self.slab_index, node))
        {
            let restored = self
                .applier
                .state
                .stable_index
                .restore_lent(self.id, self.slot);
            debug_assert!(restored, "checked lent entry before restoring");
            self.applier.state.live_count += 1;
        }
        if self.applier.state.deferred_compact && self.applier.state.active_dense_loans == 0 {
            self.applier.finish_deferred_compact();
        }
    }
}
