use std::any::{Any, TypeId};

use super::{
    DenseSlot, LentNode, MemoryApplier, PooledShell, SlabTier, TypedRestore, node_slab::TypedSlab,
};
use crate::{Applier, Node, NodeId, RecyclableShell, RecycleOrigin, recycled_node::take_once};

// Frees a popped slab-backed recycled node if `reset` unwinds before reattachment.
struct PooledSlabSlotGuard<'a, N: Node + 'static> {
    slab: &'a mut TypedSlab<N>,
    index: u32,
}

impl<N: Node + 'static> PooledSlabSlotGuard<'_, N> {
    #[inline]
    fn commit(self) {
        std::mem::forget(self);
    }
}

impl<N: Node + 'static> Drop for PooledSlabSlotGuard<'_, N> {
    #[cold]
    #[inline(never)]
    fn drop(&mut self) {
        drop(self.slab.remove_slot(self.index));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeVirtuality {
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

#[derive(Clone, Copy)]
pub(crate) struct EmittedNode {
    pub(crate) id: NodeId,
    pub(crate) generation: u32,
    pub(crate) mounted_under: Option<NodeId>,
}

#[derive(Clone, Copy)]
enum FreshBoxedDest {
    HighId,
    Dense(Option<NodeId>),
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "typed slab ops in own module"
)]
impl MemoryApplier {
    #[inline]
    fn alloc_fresh_typed<N: Node + 'static, S, R>(
        &mut self,
        state: S,
        init: impl FnOnce(&mut S) -> N,
        prepare: impl FnOnce(S, &mut N, NodeId) -> R,
        mount_parent: Option<NodeId>,
        tier: SlabTier,
    ) -> (EmittedNode, R) {
        let stable_id = self.state.alloc_fresh_stable_id();
        if stable_id >= Self::HIGH_ID_THRESHOLD {
            return self.alloc_fresh_boxed_fallback(
                state,
                init,
                prepare,
                stable_id,
                FreshBoxedDest::HighId,
            );
        }
        let mount = mount_parent.filter(|&parent| parent != stable_id);
        let mut virtuality = NodeVirtuality::Concrete;
        let Some((slab_id, slab)) = self.state.slabs.slab_mut_or_create::<N>(tier) else {
            return self.alloc_fresh_boxed_fallback(
                state,
                init,
                prepare,
                stable_id,
                FreshBoxedDest::Dense(mount),
            );
        };
        let (index, outcome) = slab.alloc_with(state, init, |state, node| {
            let outcome = prepare(state, node, stable_id);
            virtuality = NodeVirtuality::of(node);
            if let Some(parent) = mount {
                node.mount_under(parent, stable_id);
            }
            outcome
        });
        let slot = DenseSlot::slab_in_bounds(slab_id, index);
        self.attach_fresh_dense_slot(stable_id, slot, virtuality);
        (
            EmittedNode {
                id: stable_id,
                generation: 0,
                mounted_under: mount,
            },
            outcome,
        )
    }

    #[cold]
    #[inline(never)]
    fn alloc_fresh_boxed_fallback<N: Node + 'static, S, R>(
        &mut self,
        mut state: S,
        init: impl FnOnce(&mut S) -> N,
        prepare: impl FnOnce(S, &mut N, NodeId) -> R,
        stable_id: NodeId,
        dest: FreshBoxedDest,
    ) -> (EmittedNode, R) {
        let mut node = Box::write(Box::new_uninit(), init(&mut state));
        let outcome = prepare(state, &mut node, stable_id);
        let emitted = match dest {
            FreshBoxedDest::HighId => self.finish_fresh_high_id(stable_id, node),
            FreshBoxedDest::Dense(mount) => self.finish_fresh_boxed(stable_id, node, mount),
        };
        (emitted, outcome)
    }

    #[cold]
    #[inline(never)]
    fn finish_fresh_high_id(&mut self, stable_id: NodeId, node: Box<dyn Node>) -> EmittedNode {
        self.insert_high_id_node(stable_id, node, RecycleOrigin::Cold);
        EmittedNode {
            id: stable_id,
            generation: self.node_generation(stable_id),
            mounted_under: None,
        }
    }

    #[cold]
    #[inline(never)]
    fn finish_fresh_boxed(
        &mut self,
        stable_id: NodeId,
        mut node: Box<dyn Node>,
        mount: Option<NodeId>,
    ) -> EmittedNode {
        let virtuality = NodeVirtuality::of(&*node);
        if let Some(parent) = mount {
            node.mount_under(parent, stable_id);
        }
        let slot = self.state.slabs.insert_boxed(node);
        self.attach_fresh_dense_slot(stable_id, slot, virtuality);
        EmittedNode {
            id: stable_id,
            generation: 0,
            mounted_under: mount,
        }
    }

    // Creates a fresh node of concrete type `N` directly inside `TypedSlab<N>`
    // with no per-node `Box` allocation, optionally mounting it in place under
    // `mount_parent`.
    pub(crate) fn create_typed<N: Node + 'static>(
        &mut self,
        init: impl FnOnce() -> N,
        mount_parent: Option<NodeId>,
    ) -> EmittedNode {
        self.alloc_fresh_typed(
            (),
            |()| init(),
            |(), _, _| {},
            mount_parent,
            SlabTier::Secondary,
        )
        .0
    }

    // Creates a fresh virtual node directly inside `TypedSlab<N>` and assigns
    // its `NodeId` in place with no per-node `Box` allocation.
    #[inline]
    pub(crate) fn create_virtual_typed<N: Node + 'static>(
        &mut self,
        init: impl FnOnce() -> N,
    ) -> NodeId {
        let mut init = Some(init);
        self.create_virtual_typed_dyn::<N>(&mut || take_once(&mut init)())
    }

    #[inline(never)]
    fn create_virtual_typed_dyn<N: Node + 'static>(
        &mut self,
        init: &mut dyn FnMut() -> N,
    ) -> NodeId {
        self.alloc_fresh_typed::<N, (), ()>(
            (),
            |()| init(),
            |(), node, id| {
                debug_assert!(node.is_virtual(), "a virtual node reports `is_virtual`");
                node.set_node_id(id);
            },
            None,
            SlabTier::Primary,
        )
        .0
        .id
    }

    // Emits a recyclable node of concrete type `N`, reusing a pooled shell in
    // place when available or constructing directly inside `TypedSlab<N>`.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn emit_recyclable_typed<N: Node + 'static, S, R>(
        &mut self,
        mut state: S,
        init: impl FnOnce(&mut S) -> N,
        mut on_new: impl FnOnce(S, &mut N, RecyclableShell) -> R,
        mount_parent: Option<NodeId>,
    ) -> (EmittedNode, R) {
        let key = TypeId::of::<N>();
        if let Some(pooled) = self.state.recycle_pools.take_or_note_fresh(key) {
            let mut pooled_state = Some(state);
            let mut pooled_on_new = Some(on_new);
            let mut outcome = None;
            if let Some(emitted) = self.emit_pooled_typed(key, pooled, &mut |node, shell| {
                outcome = Some(take_once(&mut pooled_on_new)(
                    take_once(&mut pooled_state),
                    node,
                    shell,
                ));
            }) {
                return (emitted, take_once(&mut outcome));
            }
            state = take_once(&mut pooled_state);
            on_new = take_once(&mut pooled_on_new);
        }
        self.alloc_fresh_typed(
            state,
            init,
            |state, node, _| on_new(state, node, RecyclableShell::Fresh),
            mount_parent,
            SlabTier::Primary,
        )
    }

    #[cold]
    #[inline(never)]
    fn emit_pooled_typed<N: Node + 'static>(
        &mut self,
        key: TypeId,
        pooled: crate::PooledNode,
        reset: &mut dyn FnMut(&mut N, RecyclableShell),
    ) -> Option<EmittedNode> {
        let (stable_id, shell, origin) = pooled.into_parts();
        match shell {
            PooledShell::Slab { slab, index } => {
                if let Some(typed_slab) = self.state.slabs.slab_mut::<N>(slab) {
                    let guard = PooledSlabSlotGuard {
                        slab: typed_slab,
                        index,
                    };
                    if let Some(typed) = guard.slab.slot_mut(index) {
                        reset(typed, RecyclableShell::Pooled);
                        let virtuality = NodeVirtuality::of(typed);
                        guard.commit();
                        return Some(self.finish_pooled_slab(
                            stable_id,
                            DenseSlot::slab(slab, index),
                            virtuality,
                            origin,
                        ));
                    }
                    guard.commit();
                }
                self.discard_mismatched_pooled_shell(
                    key,
                    Some(DenseSlot::slab(slab, index)),
                    std::any::type_name::<N>(),
                );
                None
            }
            PooledShell::Boxed(mut boxed) => {
                if let Some(typed) = boxed.as_any_mut().downcast_mut::<N>() {
                    reset(typed, RecyclableShell::Pooled);
                    return Some(self.finish_pooled_boxed(stable_id, boxed, origin));
                }
                self.discard_mismatched_pooled_shell(key, None, std::any::type_name::<N>());
                None
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn finish_pooled_slab(
        &mut self,
        stable_id: NodeId,
        slot: DenseSlot,
        virtuality: NodeVirtuality,
        origin: RecycleOrigin,
    ) -> EmittedNode {
        let (id, generation) = self.insert_recycled_dense_slot(stable_id, slot, virtuality, origin);
        EmittedNode {
            id,
            generation,
            mounted_under: None,
        }
    }

    #[cold]
    #[inline(never)]
    fn finish_pooled_boxed(
        &mut self,
        stable_id: NodeId,
        boxed: Box<dyn Node>,
        origin: RecycleOrigin,
    ) -> EmittedNode {
        let insertion = self.insert_recycled_node_or_create(stable_id, boxed);
        if let Some(error) = insertion.fallback_error.as_ref() {
            log::warn!(
                target: "cranpose::compose::emit",
                "discarding stale recycled stable id #{stable_id}: {error}",
            );
        }
        self.set_recycled_node_origin(insertion.id, origin);
        EmittedNode {
            id: insertion.id,
            generation: self.node_generation(insertion.id),
            mounted_under: None,
        }
    }

    #[cold]
    #[inline(never)]
    fn discard_mismatched_pooled_shell(
        &mut self,
        key: TypeId,
        slab_slot: Option<DenseSlot>,
        type_name: &'static str,
    ) {
        log::warn!(
            target: "cranpose::compose::emit",
            "discarding recycled node shell with mismatched type for {type_name}",
        );
        if let Some(slot) = slab_slot {
            self.state.slabs.free_slot(slot);
        }
        self.state.recycle_pools.pool_mut(key).note_fresh_creation();
    }

    #[inline]
    pub(super) fn attach_fresh_dense_slot(
        &mut self,
        stable_id: NodeId,
        slot: DenseSlot,
        virtuality: NodeVirtuality,
    ) {
        self.state.live_count += 1;
        self.state.stable_index.insert_fresh(stable_id, slot);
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
    ) -> (NodeId, u32) {
        if preferred_id < Self::HIGH_ID_THRESHOLD {
            match self.state.stable_index.try_reuse_slot(
                preferred_id,
                self.state.next_stable_id,
                slot,
                origin,
                virtuality,
            ) {
                Ok(generation) => {
                    self.state.live_count += 1;
                    self.state.next_stable_id = self.state.next_stable_id.max(preferred_id.next());
                    return (preferred_id, generation);
                }
                Err(reason) => {
                    return self.insert_recycled_dense_slot_fallback(
                        preferred_id,
                        reason,
                        slot,
                        virtuality,
                        origin,
                    );
                }
            }
        }
        let reason = if self.is_reserved_node_id(preferred_id) {
            crate::stable_index::SlotReuseError::Reserved
        } else {
            crate::stable_index::SlotReuseError::Expired
        };
        self.insert_recycled_dense_slot_fallback(preferred_id, reason, slot, virtuality, origin)
    }

    #[cold]
    #[inline(never)]
    fn insert_recycled_dense_slot_fallback(
        &mut self,
        preferred_id: NodeId,
        reason: crate::stable_index::SlotReuseError,
        slot: DenseSlot,
        virtuality: NodeVirtuality,
        origin: RecycleOrigin,
    ) -> (NodeId, u32) {
        let fresh_id = self.state.alloc_fresh_stable_id();
        if reason == crate::stable_index::SlotReuseError::Reserved {
            log::warn!(
                target: "cranpose::compose::emit",
                "discarding stale recycled stable id #{preferred_id}: node already exists",
            );
        }
        if fresh_id >= Self::HIGH_ID_THRESHOLD {
            if let Some(boxed) = self.state.slabs.remove_into_boxed(slot) {
                self.insert_high_id_node(fresh_id, boxed, origin);
            }
            return (fresh_id, self.node_generation(fresh_id));
        }
        self.attach_fresh_dense_slot(fresh_id, slot, virtuality);
        self.set_recycled_node_origin(fresh_id, origin);
        (fresh_id, 0)
    }

    #[cold]
    #[inline(never)]
    fn cold_node_ref_with_generation(&self, id: NodeId) -> Option<(&dyn Node, u32)> {
        if let Some((slot, generation)) = self.state.stable_index.slot_and_generation(id) {
            return self
                .state
                .slabs
                .node_ref(slot)
                .map(|node| (node, generation));
        }
        self.high_id_node_with_generation(id).ok()
    }

    #[cold]
    #[inline(never)]
    fn cold_node_mut_with_generation(&mut self, id: NodeId) -> Option<(&mut dyn Node, u32)> {
        if let Some((slot, generation)) = self.state.stable_index.slot_and_generation(id) {
            return self
                .state
                .slabs
                .node_mut(slot)
                .map(|node| (node, generation));
        }
        let slot = self.state.high_ids.get_mut(&id)?;
        let generation = slot.generation;
        slot.node.as_deref_mut().map(|node| (node, generation))
    }

    /// Borrows the live node `id` directly as `N`, skipping trait-object downcasting when `N` is
    /// stored in a typed slab.
    #[inline(never)]
    pub fn typed_ref<N: Node + 'static>(&self, id: NodeId) -> Option<&N> {
        if let Some(slot) = self.state.stable_index.low_slot(id) {
            if let Some(index) = slot.primary_index() {
                return self
                    .state
                    .slabs
                    .primary_any_ref()
                    .downcast_ref::<TypedSlab<N>>()?
                    .slot_ref(index);
            }
            if let Some(slab) = self.state.slabs.erased_any_ref(slot.slab_byte()) {
                return slab.downcast_ref::<TypedSlab<N>>()?.slot_ref(slot.index());
            }
        }
        self.typed_ref_slow::<N>(id)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn typed_ref_slow<N: Node + 'static>(&self, id: NodeId) -> Option<&N> {
        let (node, _) = self.cold_node_ref_with_generation(id)?;
        let node: &dyn Any = node;
        node.downcast_ref::<N>()
    }

    /// Borrows the live node `id` directly as `N` together with its stable-id generation,
    /// skipping trait-object downcasting when `N` is stored in a typed slab.
    #[inline(never)]
    pub fn typed_ref_with_generation<N: Node + 'static>(&self, id: NodeId) -> Option<(&N, u32)> {
        if let Some((slot, generation)) = self.state.stable_index.low_slot_and_generation(id) {
            if let Some(index) = slot.primary_index() {
                return self
                    .state
                    .slabs
                    .primary_any_ref()
                    .downcast_ref::<TypedSlab<N>>()?
                    .slot_ref(index)
                    .map(|node| (node, generation));
            }
            if let Some(slab) = self.state.slabs.erased_any_ref(slot.slab_byte()) {
                return slab
                    .downcast_ref::<TypedSlab<N>>()?
                    .slot_ref(slot.index())
                    .map(|node| (node, generation));
            }
        }
        self.typed_ref_with_generation_slow::<N>(id)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn typed_ref_with_generation_slow<N: Node + 'static>(
        &self,
        id: NodeId,
    ) -> Option<(&N, u32)> {
        let (node, generation) = self.cold_node_ref_with_generation(id)?;
        let node: &dyn Any = node;
        node.downcast_ref::<N>().map(|typed| (typed, generation))
    }

    /// Reads live nodes of type `N` with the type check of their slab kept, for a run of reads
    /// such as the children of one node.
    #[inline]
    pub fn typed_nodes<N: Node + 'static>(&self) -> super::TypedNodes<'_, N> {
        super::TypedNodes::new(self)
    }

    /// Mutably borrows the live node `id` directly as `N`, skipping trait-object downcasting when
    /// `N` is stored in a typed slab.
    #[inline(never)]
    pub fn typed_mut<N: Node + 'static>(&mut self, id: NodeId) -> Option<&mut N> {
        if let Some(slot) = self.state.stable_index.low_slot(id) {
            if let Some(index) = slot.primary_index() {
                return self
                    .state
                    .slabs
                    .primary_any_mut()
                    .downcast_mut::<TypedSlab<N>>()?
                    .slot_mut(index);
            }
            if self.state.slabs.has_slab(slot.slab_byte()) {
                return self
                    .state
                    .slabs
                    .slab_mut::<N>(slot.slab_byte())?
                    .slot_mut(slot.index());
            }
        }
        self.typed_mut_slow::<N>(id)
    }

    #[cold]
    #[inline(never)]
    fn typed_mut_slow<N: Node + 'static>(&mut self, id: NodeId) -> Option<&mut N> {
        let (node, _) = self.cold_node_mut_with_generation(id)?;
        let node: &mut dyn Any = node;
        node.downcast_mut::<N>()
    }

    /// Mutably borrows the live node `id` directly as `N` together with its stable-id generation.
    #[inline(never)]
    pub fn typed_mut_with_generation<N: Node + 'static>(
        &mut self,
        id: NodeId,
    ) -> Option<(&mut N, u32)> {
        if let Some((slot, generation)) = self.state.stable_index.low_slot_and_generation(id) {
            if let Some(index) = slot.primary_index() {
                return self
                    .state
                    .slabs
                    .primary_any_mut()
                    .downcast_mut::<TypedSlab<N>>()?
                    .slot_mut(index)
                    .map(|node| (node, generation));
            }
            if self.state.slabs.has_slab(slot.slab_byte()) {
                return self
                    .state
                    .slabs
                    .slab_mut::<N>(slot.slab_byte())?
                    .slot_mut(slot.index())
                    .map(|node| (node, generation));
            }
        }
        self.typed_mut_with_generation_slow::<N>(id)
    }

    #[cold]
    #[inline(never)]
    fn typed_mut_with_generation_slow<N: Node + 'static>(
        &mut self,
        id: NodeId,
    ) -> Option<(&mut N, u32)> {
        let (node, generation) = self.cold_node_mut_with_generation(id)?;
        let node: &mut dyn Any = node;
        node.downcast_mut::<N>().map(|typed| (typed, generation))
    }

    pub(crate) fn join_made_children_typed<N: Node + 'static>(
        &mut self,
        parent_id: NodeId,
        children: &[NodeId],
    ) -> bool {
        let super::MemoryApplierState {
            stable_index,
            slabs,
            ..
        } = &mut self.state;
        if let Some(index) = stable_index
            .low_slot(parent_id)
            .and_then(DenseSlot::primary_index)
            && let Some(slab) = slabs.primary_any_mut().downcast_mut::<TypedSlab<N>>()
            && let Some(parent) = slab.slot_mut(index)
        {
            if !parent.join_made_children(children) {
                return false;
            }
            let primary: &TypedSlab<N> = &*slab;
            let bound = if let Some(parent) = primary.slot_ref(index) {
                let mut nodes = super::TypedNodes::from_primary(stable_index, primary);
                parent.bind_joined_made_children_typed(parent_id, children, &mut nodes)
            } else {
                true
            };
            if !bound {
                self.bind_joined_made_children_slow::<N>(index, children);
            }
            self.record_structural_change(parent_id);
            return true;
        }
        self.join_made_children_fallback(parent_id, children)
    }

    #[cold]
    #[inline(never)]
    fn bind_joined_made_children_slow<N: Node + 'static>(&self, index: u32, children: &[NodeId]) {
        if let Some(parent) = self
            .state
            .slabs
            .primary_any_ref()
            .downcast_ref::<TypedSlab<N>>()
            .and_then(|slab| slab.slot_ref(index))
        {
            parent.bind_joined_made_children(children, self);
        }
    }

    #[cold]
    #[inline(never)]
    fn join_made_children_fallback(&mut self, parent_id: NodeId, children: &[NodeId]) -> bool {
        <Self as Applier>::join_made_children(self, parent_id, children)
    }

    /// Lends the node `id` as a concrete `N` on the stack while `read` accesses both the node and
    /// the rest of the applier, avoiding heap allocation for slab-stored nodes.
    pub fn with_lent_typed<N: Node + 'static, R>(
        &mut self,
        id: NodeId,
        read: impl FnOnce(&mut N, &mut Self) -> R,
    ) -> Option<R> {
        if let Some(slot) = self.state.stable_index.slot(id)
            && let Some(slab_id) = slot.slab_id()
            && self.state.slabs.slab_ref::<N>(slab_id).is_some()
        {
            let mut restore = TypedRestore::<N>::take(self, id, slot, slab_id)?;
            let (node, applier) = restore.parts();
            return Some(read(node, applier));
        }
        let mut lent = LentNode::take(self, id)?;
        let (node, applier) = lent.parts();
        let typed = node.as_any_mut().downcast_mut::<N>()?;
        Some(read(typed, applier))
    }
}
