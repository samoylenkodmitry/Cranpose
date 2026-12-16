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
    Dense { physical: usize, slot: DenseSlot },
    High(NodeId),
}

impl<'a> LentNode<'a> {
    #[inline]
    pub(super) fn take(applier: &'a mut MemoryApplier, id: NodeId) -> Option<Self> {
        let (place, node) = match applier.resolve_node_index(id) {
            Some(physical) => {
                let slot = *applier.state.slots.get(physical)?;
                if slot.is_empty() {
                    return None;
                }
                let node = applier.state.slabs.take_boxed_temporarily(slot)?;
                applier.state.slots[physical] = DenseSlot::EMPTY;
                applier.state.live_count -= 1;
                (Place::Dense { physical, slot }, node)
            }
            None => (
                Place::High(id),
                applier.state.high_ids.get_mut(&id)?.node.take()?,
            ),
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
        if let Place::Dense { physical, slot } = self.place {
            if let Some(held) = self.applier.state.slots.get_mut(physical)
                && held.is_empty()
            {
                self.applier.state.slabs.put_back_boxed(slot, node);
                *held = slot;
                self.applier.state.live_count += 1;
                return;
            }
            self.applier.state.slabs.free_slot(slot);
            return;
        }
        put_back_high(self.applier, self.place, node);
    }
}

// Puts `node` back into the slot of its high id. A slot that the reader
// filled meanwhile, dense or high, keeps what it holds, and `node` drops.
#[cold]
#[inline(never)]
fn put_back_high(applier: &mut MemoryApplier, place: Place, node: Box<dyn Node>) {
    if let Place::High(id) = place
        && let Some(slot) = applier.state.high_ids.get_mut(&id)
        && slot.node.is_none()
    {
        slot.node = Some(node);
    }
}

// Restores a typed node lent on the stack into its concrete `TypedSlab<N>` slot.
pub(super) struct TypedRestore<'a, N: Node + 'static> {
    applier: &'a mut MemoryApplier,
    physical: usize,
    slot: DenseSlot,
    slab_id: u16,
    slab_index: u32,
    node: Option<N>,
}

impl<'a, N: Node + 'static> TypedRestore<'a, N> {
    #[inline]
    pub(super) fn take(
        applier: &'a mut MemoryApplier,
        physical: usize,
        slot: DenseSlot,
        slab_id: u16,
    ) -> Option<Self> {
        let slab_index = slot.index();
        let node = applier
            .state
            .slabs
            .slab_mut::<N>(slab_id)?
            .take_slot_temporarily(slab_index)?;
        applier.state.slots[physical] = DenseSlot::EMPTY;
        applier.state.live_count -= 1;
        Some(Self {
            applier,
            physical,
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
        if let Some(held) = self.applier.state.slots.get_mut(self.physical)
            && held.is_empty()
        {
            if let Some(slab) = self.applier.state.slabs.slab_mut::<N>(self.slab_id) {
                slab.put_back_slot(self.slab_index, node);
            }
            *held = self.slot;
            self.applier.state.live_count += 1;
            return;
        }
        self.applier.state.slabs.free_slot(self.slot);
    }
}
