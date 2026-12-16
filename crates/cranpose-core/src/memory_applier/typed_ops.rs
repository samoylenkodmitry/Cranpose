#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeVirtuality {
    Concrete,
    Virtual,
}

impl NodeVirtuality {
    #[inline]
    pub(super) fn of<N: Node + ?Sized>(node: &N) -> Self {
        if node.is_virtual() {
            Self::Virtual
        } else {
            Self::Concrete
        }
    }
}

use std::{any::TypeId, cmp::Reverse};

use super::{DenseSlot, LentNode, MemoryApplier, PooledShell, TypedRestore};
use crate::{Applier, Node, NodeId, RecyclableShell, RecycleOrigin};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "typed slab ops in own module"
)]
impl MemoryApplier {
    // Creates a fresh node of concrete type `N` directly inside `TypedSlab<N>`
    // with no per-node `Box` allocation.
    pub(crate) fn create_typed<N: Node + 'static>(&mut self, init: impl FnOnce() -> N) -> NodeId {
        let stable_id = self.state.next_stable_id;
        self.state.next_stable_id = self.state.next_stable_id.next();
        if stable_id >= Self::HIGH_ID_THRESHOLD {
            self.insert_high_id_node(stable_id, Box::new(init()), RecycleOrigin::Cold);
            return stable_id;
        }
        let (slab_id, slab) = self.state.slabs.slab_mut_or_create::<N>();
        let mut virtuality = NodeVirtuality::Concrete;
        let index = slab.alloc_with(init, |node| {
            virtuality = NodeVirtuality::of(node);
        });
        self.attach_fresh_dense_slot(stable_id, DenseSlot::slab(slab_id, index), virtuality);
        stable_id
    }

    // Emits a recyclable node of concrete type `N`, reusing a pooled shell in
    // place when available or constructing directly inside `TypedSlab<N>`.
    pub(crate) fn emit_recyclable_typed<N: Node + 'static>(
        &mut self,
        init: impl FnOnce() -> N,
        reset: impl FnOnce(&mut N, RecyclableShell),
    ) -> NodeId {
        let key = TypeId::of::<N>();
        let taken = {
            let pool = self.state.recycle_pools.entry(key).or_default();
            match pool.take() {
                Some(pooled) => Some(pooled),
                None => {
                    pool.note_fresh_creation();
                    None
                }
            }
        };
        if let Some(pooled) = taken {
            let (stable_id, shell, origin) = pooled.into_parts();
            match shell {
                PooledShell::Slab { slab, index } => {
                    if let Some(typed) = self
                        .state
                        .slabs
                        .slab_mut::<N>(slab)
                        .and_then(|s| s.slot_mut(index))
                    {
                        reset(typed, RecyclableShell::Pooled);
                        let virtuality = NodeVirtuality::of(typed);
                        return self.insert_recycled_dense_slot(
                            stable_id,
                            DenseSlot::slab(slab, index),
                            virtuality,
                            origin,
                        );
                    }
                    log::warn!(
                        target: "cranpose::compose::emit",
                        "discarding recycled node shell with mismatched type for {}",
                        std::any::type_name::<N>(),
                    );
                    self.state.slabs.free_slot(DenseSlot::slab(slab, index));
                    self.state
                        .recycle_pools
                        .entry(key)
                        .or_default()
                        .note_fresh_creation();
                }
                PooledShell::Boxed(mut boxed) => {
                    if let Some(typed) = boxed.as_any_mut().downcast_mut::<N>() {
                        reset(typed, RecyclableShell::Pooled);
                        let insertion = self.insert_recycled_node_or_create(stable_id, boxed);
                        if let Some(error) = insertion.fallback_error.as_ref() {
                            log::warn!(
                                target: "cranpose::compose::emit",
                                "discarding stale recycled stable id #{stable_id}: {error}",
                            );
                        }
                        self.set_recycled_node_origin(insertion.id, origin);
                        return insertion.id;
                    }
                    log::warn!(
                        target: "cranpose::compose::emit",
                        "discarding recycled node shell with mismatched type for {}",
                        std::any::type_name::<N>(),
                    );
                    self.state
                        .recycle_pools
                        .entry(key)
                        .or_default()
                        .note_fresh_creation();
                }
            }
        }

        let stable_id = self.state.next_stable_id;
        self.state.next_stable_id = self.state.next_stable_id.next();
        if stable_id >= Self::HIGH_ID_THRESHOLD {
            let mut node = Box::write(Box::new_uninit(), init());
            reset(&mut node, RecyclableShell::Fresh);
            self.insert_high_id_node(stable_id, node, RecycleOrigin::Cold);
            return stable_id;
        }
        let (slab_id, slab) = self.state.slabs.slab_mut_or_create::<N>();
        let mut virtuality = NodeVirtuality::Concrete;
        let index = slab.alloc_with(init, |node| {
            reset(node, RecyclableShell::Fresh);
            virtuality = NodeVirtuality::of(node);
        });
        self.attach_fresh_dense_slot(stable_id, DenseSlot::slab(slab_id, index), virtuality);
        stable_id
    }

    pub(super) fn attach_fresh_dense_slot(
        &mut self,
        stable_id: NodeId,
        slot: DenseSlot,
        virtuality: NodeVirtuality,
    ) {
        let physical_id = if let Some(Reverse(id)) = self.state.free_ids.pop() {
            debug_assert!(
                self.state.slots[id].is_empty(),
                "freelist entry {id} is not empty"
            );
            self.state.slots[id] = slot;
            self.state.physical_stable_ids[id] = Self::pack_stable_id(stable_id);
            self.state.physical_warm_recycled_origins[id] = RecycleOrigin::Cold;
            id
        } else {
            self.ensure_dense_node_storage_capacity();
            let id = self.state.slots.len();
            self.state.slots.push(slot);
            self.state
                .physical_stable_ids
                .push(Self::pack_stable_id(stable_id));
            self.state
                .physical_warm_recycled_origins
                .push(RecycleOrigin::Cold);
            id
        };
        self.state.live_count += 1;
        self.state.stable_index.insert_fresh(stable_id, physical_id);
        if virtuality == NodeVirtuality::Virtual {
            self.state.stable_index.mark_virtual(stable_id);
        }
    }

    fn insert_recycled_dense_slot(
        &mut self,
        preferred_id: NodeId,
        slot: DenseSlot,
        virtuality: NodeVirtuality,
        origin: RecycleOrigin,
    ) -> NodeId {
        if self.contains_node_id(preferred_id) || preferred_id >= Self::HIGH_ID_THRESHOLD {
            let fresh_id = self.state.next_stable_id;
            self.state.next_stable_id = self.state.next_stable_id.next();
            if self.contains_node_id(preferred_id) {
                log::warn!(
                    target: "cranpose::compose::emit",
                    "discarding stale recycled stable id #{preferred_id}: node already exists",
                );
            }
            if fresh_id >= Self::HIGH_ID_THRESHOLD {
                if let Some(boxed) = self.state.slabs.take_boxed_temporarily(slot) {
                    self.state.slabs.free_slot(slot);
                    self.insert_high_id_node(fresh_id, boxed, origin);
                }
                return fresh_id;
            }
            self.attach_fresh_dense_slot(fresh_id, slot, virtuality);
            self.set_recycled_node_origin(fresh_id, origin);
            return fresh_id;
        }

        let physical_id = if let Some(Reverse(free_physical_id)) = self.state.free_ids.pop() {
            self.state.slots[free_physical_id] = slot;
            self.state.physical_stable_ids[free_physical_id] = Self::pack_stable_id(preferred_id);
            self.state.physical_warm_recycled_origins[free_physical_id] = origin;
            free_physical_id
        } else {
            self.ensure_dense_node_storage_capacity();
            let physical_id = self.state.slots.len();
            self.state.slots.push(slot);
            self.state
                .physical_stable_ids
                .push(Self::pack_stable_id(preferred_id));
            self.state.physical_warm_recycled_origins.push(origin);
            physical_id
        };
        self.state.live_count += 1;
        self.state.next_stable_id = self.state.next_stable_id.max(preferred_id.next());
        self.state.stable_index.set_slot(preferred_id, physical_id);
        if virtuality == NodeVirtuality::Virtual {
            self.state.stable_index.mark_virtual(preferred_id);
        }
        preferred_id
    }

    /// Borrows the live node `id` directly as `N`, skipping trait-object downcasting when `N` is
    /// stored in a typed slab.
    #[inline]
    pub fn typed_ref<N: Node + 'static>(&self, id: NodeId) -> Option<&N> {
        match self.resolve_node_index(id) {
            Some(physical_id) => {
                let slot = *self.state.slots.get(physical_id)?;
                self.state.slabs.typed_ref::<N>(slot)
            }
            None => (self.high_id_node(id).ok()? as &dyn std::any::Any).downcast_ref::<N>(),
        }
    }

    /// Mutably borrows the live node `id` directly as `N`, skipping trait-object downcasting when
    /// `N` is stored in a typed slab.
    #[inline]
    pub fn typed_mut<N: Node + 'static>(&mut self, id: NodeId) -> Option<&mut N> {
        match self.resolve_node_index(id) {
            Some(physical_id) => {
                let slot = *self.state.slots.get(physical_id)?;
                self.state.slabs.typed_mut::<N>(slot)
            }
            None => self
                .high_id_node_mut(id)
                .ok()?
                .as_any_mut()
                .downcast_mut::<N>(),
        }
    }

    /// Lends the node `id` as a concrete `N` on the stack while `read` accesses both the node and
    /// the rest of the applier, avoiding heap allocation for slab-stored nodes.
    pub fn with_lent_typed<N: Node + 'static, R>(
        &mut self,
        id: NodeId,
        read: impl FnOnce(&mut N, &mut Self) -> R,
    ) -> Option<R> {
        if let Some(physical) = self.resolve_node_index(id) {
            let slot = *self.state.slots.get(physical)?;
            if let Some(slab_id) = slot.slab_id()
                && self.state.slabs.slab_ref::<N>(slab_id).is_some()
            {
                let mut restore = TypedRestore::<N>::take(self, physical, slot, slab_id)?;
                let (node, applier) = restore.parts();
                return Some(read(node, applier));
            }
        }
        let mut lent = LentNode::take(self, id)?;
        let (node, applier) = lent.parts();
        let typed = node.as_any_mut().downcast_mut::<N>()?;
        Some(read(typed, applier))
    }
}
