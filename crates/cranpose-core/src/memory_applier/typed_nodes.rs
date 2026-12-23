use super::{MemoryApplier, node_slab::TypedSlab};
use crate::{Node, NodeId};

/// Reads live nodes of type `N` by id, as [`MemoryApplier::typed_ref`] does,
/// keeping the typed slab of the first one it finds: the reads of a node's
/// children skip the type check of that slab.
pub struct TypedNodes<'a, N: Node + 'static> {
    applier: &'a MemoryApplier,
    slab: Option<(u8, &'a TypedSlab<N>)>,
}

impl<'a, N: Node + 'static> TypedNodes<'a, N> {
    pub(super) fn new(applier: &'a MemoryApplier) -> Self {
        let slab = applier
            .state
            .slabs
            .slab_id_for::<N>()
            .and_then(|id| applier.state.slabs.slab_ref::<N>(id).map(|slab| (id, slab)));
        Self { applier, slab }
    }

    /// The live node `id` as an `N`; `None` when no such node lives or it
    /// is of another type.
    #[inline]
    pub fn get(&mut self, id: NodeId) -> Option<&'a N> {
        let applier = self.applier;
        if let Some(slot) = applier.state.stable_index.low_slot(id) {
            if let Some((kept, slab)) = self.slab
                && slot.slab_byte() == kept
            {
                return slab.slot_ref(slot.index());
            }
            if !slot.is_boxed() {
                return None;
            }
        }
        self.slow_node(id)
    }

    /// The live node `id` as an `N` together with its stable-id generation;
    /// `None` when no such node lives or it is of another type.
    #[inline]
    pub fn node_with_generation(&mut self, id: NodeId) -> Option<(&'a N, u32)> {
        let applier = self.applier;
        if let Some((slot, generation)) = applier.state.stable_index.low_slot_and_generation(id) {
            if let Some((kept, slab)) = self.slab
                && slot.slab_byte() == kept
            {
                return slab.slot_ref(slot.index()).map(|node| (node, generation));
            }
            if !slot.is_boxed() {
                return None;
            }
        }
        self.node_with_generation_slow(id)
    }

    #[cold]
    #[inline(never)]
    fn slow_node(&self, id: NodeId) -> Option<&'a N> {
        let applier = self.applier;
        if let Some(slot) = applier.state.stable_index.slot(id) {
            if let Some((kept, slab)) = self.slab
                && slot.slab_byte() == kept
            {
                return slab.slot_ref(slot.index());
            }
            if slot.is_boxed() {
                return applier.state.slabs.boxed_typed_ref::<N>(slot);
            }
            return None;
        }
        applier
            .high_id_typed_ref_with_generation::<N>(id)
            .map(|(node, _)| node)
    }

    #[cold]
    #[inline(never)]
    fn node_with_generation_slow(&self, id: NodeId) -> Option<(&'a N, u32)> {
        let applier = self.applier;
        if let Some((slot, generation)) = applier.state.stable_index.slot_and_generation(id) {
            let node = if let Some((kept, slab)) = self.slab
                && slot.slab_byte() == kept
            {
                slab.slot_ref(slot.index())
            } else if slot.is_boxed() {
                applier.state.slabs.boxed_typed_ref::<N>(slot)
            } else {
                None
            }?;
            return Some((node, generation));
        }
        applier.high_id_typed_ref_with_generation::<N>(id)
    }
}
