use super::{MemoryApplier, node_slab::TypedSlab};
use crate::{Node, NodeId, stable_index::StableIndex};

/// Reads live nodes of type `N` by id, as [`MemoryApplier::typed_ref`] does,
/// keeping the typed slab of the first one it finds: the reads of a node's
/// children skip the type check of that slab.
pub struct TypedNodes<'a, N: Node + 'static> {
    applier: Option<&'a MemoryApplier>,
    stable_index: &'a StableIndex,
    slab: Option<(u8, &'a TypedSlab<N>)>,
}

impl<'a, N: Node + 'static> TypedNodes<'a, N> {
    #[inline]
    pub(super) fn new(applier: &'a MemoryApplier) -> Self {
        let slab = if let Some(primary) = applier
            .state
            .slabs
            .primary_any_ref()
            .downcast_ref::<TypedSlab<N>>()
        {
            Some((0, primary))
        } else {
            applier
                .state
                .slabs
                .slab_id_for::<N>()
                .and_then(|id| applier.state.slabs.slab_ref::<N>(id).map(|slab| (id, slab)))
        };
        Self {
            applier: Some(applier),
            stable_index: &applier.state.stable_index,
            slab,
        }
    }

    #[inline]
    pub(super) fn from_primary(stable_index: &'a StableIndex, primary: &'a TypedSlab<N>) -> Self {
        Self {
            applier: None,
            stable_index,
            slab: Some((0, primary)),
        }
    }

    /// The live node `id` as an `N`; `None` when no such node lives or it
    /// is of another type.
    #[inline]
    pub fn get(&mut self, id: NodeId) -> Option<&'a N> {
        if let Some(slot) = self.stable_index.low_slot(id) {
            if let Some((kept, slab)) = self.slab
                && slot.slab_byte() == kept
            {
                return slab.slot_ref(slot.index());
            }
            if !slot.is_boxed() {
                return None;
            }
        }
        self.applier?.typed_ref_slow::<N>(id)
    }

    /// The live node `id` as an `N` together with its stable-id generation;
    /// `None` when no such node lives or it is of another type.
    #[inline]
    pub fn node_with_generation(&mut self, id: NodeId) -> Option<(&'a N, u32)> {
        if let Some((slot, generation)) = self.stable_index.low_slot_and_generation(id) {
            if let Some((kept, slab)) = self.slab
                && slot.slab_byte() == kept
            {
                return slab.slot_ref(slot.index()).map(|node| (node, generation));
            }
            if !slot.is_boxed() {
                return None;
            }
        }
        self.applier?.typed_ref_with_generation_slow::<N>(id)
    }
}
