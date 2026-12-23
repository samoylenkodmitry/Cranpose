use super::{MemoryApplier, node_slab::TypedSlab};
use crate::{Node, NodeId};

/// Reads live nodes of type `N` by id, as [`MemoryApplier::typed_ref`] does,
/// keeping the typed slab of the first one it finds: the reads of a node's
/// children skip the type check of that slab.
pub struct TypedNodes<'a, N: Node + 'static> {
    applier: &'a MemoryApplier,
    slab: Option<(u16, &'a TypedSlab<N>)>,
}

impl<'a, N: Node + 'static> TypedNodes<'a, N> {
    pub(super) fn new(applier: &'a MemoryApplier) -> Self {
        Self {
            applier,
            slab: None,
        }
    }

    /// The live node `id` as an `N`; `None` when no such node lives or it
    /// is of another type.
    #[inline]
    pub fn get(&mut self, id: NodeId) -> Option<&'a N> {
        let applier = self.applier;
        let Some(physical) = applier.resolve_node_index(id) else {
            return applier.typed_ref::<N>(id);
        };
        let slot = *applier.state.slots.get(physical)?;
        match (slot.slab_id(), self.slab) {
            (Some(slab_id), Some((kept, slab))) if slab_id == kept => slab.slot_ref(slot.index()),
            (Some(slab_id), _) => self.read_and_keep_slab(slab_id, slot.index()),
            (None, _) => applier.state.slabs.typed_ref::<N>(slot),
        }
    }

    /// The live node `id` as an `N` together with its stable-id generation;
    /// `None` when no such node lives or it is of another type.
    #[inline]
    pub fn node_with_generation(&mut self, id: NodeId) -> Option<(&'a N, u32)> {
        let applier = self.applier;
        let Some((physical, generation)) = applier.resolve_node_index_with_generation(id) else {
            return applier.typed_ref_with_generation::<N>(id);
        };
        let slot = *applier.state.slots.get(physical)?;
        let node = match (slot.slab_id(), self.slab) {
            (Some(slab_id), Some((kept, slab))) if slab_id == kept => slab.slot_ref(slot.index()),
            (Some(slab_id), _) => self.read_and_keep_slab(slab_id, slot.index()),
            (None, _) => applier.state.slabs.typed_ref::<N>(slot),
        }?;
        Some((node, generation))
    }

    // Reads slot `index` of slab `slab_id`, keeping the slab when it holds
    // `N`s. Out of line: the children of a node mostly share one slab.
    #[inline(never)]
    fn read_and_keep_slab(&mut self, slab_id: u16, index: u32) -> Option<&'a N> {
        let slab = self.applier.state.slabs.slab_ref::<N>(slab_id)?;
        self.slab = Some((slab_id, slab));
        slab.slot_ref(index)
    }
}
