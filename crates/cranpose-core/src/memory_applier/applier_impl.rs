use std::any::TypeId;

use super::{HighIdSlot, MemoryApplier, typed_ops::NodeVirtuality};
use crate::{
    Applier, Node, NodeError, NodeId, RecycleOrigin, RecycledNode, RecycledNodeInsertion,
    collections::map::HashMap, stable_index::StableIndex,
};

impl Applier for MemoryApplier {
    #[inline]
    fn as_memory_applier_mut(&mut self) -> Option<&mut MemoryApplier> {
        Some(self)
    }

    #[inline]
    fn record_structural_change(&mut self, parent_id: NodeId) {
        if self.state.structural_change_parents.last() != Some(&parent_id) {
            self.state.structural_change_parents.push(parent_id);
        }
    }

    fn join_made_children(&mut self, parent_id: NodeId, children: &[NodeId]) -> bool {
        let primary_index = self
            .state
            .stable_index
            .low_slot(parent_id)
            .and_then(super::dense_slot::DenseSlot::primary_index);
        let parent = match primary_index {
            Some(index) => self
                .state
                .slabs
                .primary_mut()
                .node_mut_result(index, parent_id),
            None => self.node_mut_slow(parent_id),
        };
        let Ok(parent) = parent else {
            return false;
        };
        if !parent.join_made_children(children) {
            return false;
        }
        let parent_ref = match primary_index {
            Some(index) => self.state.slabs.primary_ref().node_ref(index),
            None => self.get_ref(parent_id).ok(),
        };
        if let Some(parent) = parent_ref {
            parent.bind_joined_made_children(children, self);
        }
        self.record_structural_change(parent_id);
        true
    }

    fn create(&mut self, node: Box<dyn Node>) -> NodeId {
        let stable_id = self.state.alloc_fresh_stable_id();
        if stable_id >= Self::HIGH_ID_THRESHOLD {
            self.insert_high_id_node(stable_id, node, RecycleOrigin::Cold);
            return stable_id;
        }

        let virtuality = NodeVirtuality::of(&*node);
        let slot = self.state.slabs.insert_boxed(node);
        self.attach_fresh_dense_slot(stable_id, slot, virtuality);
        stable_id
    }

    fn node_generation(&self, id: NodeId) -> u32 {
        if id >= Self::HIGH_ID_THRESHOLD {
            return self
                .state
                .high_ids
                .get(&id)
                .map_or(0, |slot| slot.generation);
        }
        self.state.stable_index.generation(id)
    }

    #[inline(never)]
    fn get_mut(&mut self, id: NodeId) -> Result<&mut dyn Node, NodeError> {
        if let Some(slot) = self.state.stable_index.low_slot(id)
            && let Some(index) = slot.primary_index()
        {
            return self.state.slabs.primary_mut().node_mut_result(index, id);
        }
        self.node_mut_slow(id)
    }

    fn remove(&mut self, id: NodeId) -> Result<(), NodeError> {
        self.state.bubble_passes.forget();
        self.remove_subtree_postorder(id).map(|_| ())
    }

    fn begin_bubble_batch(&mut self) {
        self.state.bubble_passes.begin_batch();
    }

    fn note_layout_dirt(&mut self, id: NodeId) {
        self.state.layout_dirt_roots.note(id);
    }

    fn end_bubble_batch(&mut self) {
        self.state.bubble_passes.end_batch();
        if self.state.bubble_passes.is_idle() && self.state.stable_index.far_dominates() {
            self.state.stable_index.recenter_low_window();
            self.state.bubble_passes.clear_dense();
        }
    }

    fn forget_bubble_passes(&mut self) {
        self.state.bubble_passes.forget();
    }

    fn bubble_passes_of(&mut self, id: NodeId) -> Option<u8> {
        if let Some(index) = self.state.stable_index.low_live_index(id) {
            return Some(self.state.bubble_passes.passed(index));
        }
        self.state
            .stable_index
            .slot(id)
            .map(|_| self.state.bubble_passes.passed_elsewhere(id))
    }

    fn note_bubble_pass(&mut self, id: NodeId, flags: u8) -> bool {
        if let Some(index) = self.state.stable_index.low_live_index(id) {
            return self.state.bubble_passes.note(index, flags);
        }
        self.state
            .stable_index
            .slot(id)
            .is_some_and(|_| self.state.bubble_passes.note_elsewhere(id, flags))
    }

    fn bubble_node(&mut self, id: NodeId, flags: u8, note: bool) -> Option<&mut dyn Node> {
        if let Some((slot, index)) = self.state.stable_index.low_slot_and_index(id)
            && slot.is_live()
        {
            if note && self.state.bubble_passes.note(index, flags) {
                return None;
            }
            return self.state.slabs.node_mut(slot);
        }
        self.bubble_node_slow(id, flags, note)
    }

    #[inline]
    fn get_ref(&self, id: NodeId) -> Result<&dyn Node, NodeError> {
        Self::get_ref(self, id)
    }

    fn insert_recycled_node_or_create(
        &mut self,
        stable_id: NodeId,
        node: Box<dyn Node>,
    ) -> RecycledNodeInsertion {
        if self.is_reserved_node_id(stable_id) {
            let id = self.create(node);
            return RecycledNodeInsertion::fresh(
                id,
                Some(NodeError::AlreadyExists { id: stable_id }),
            );
        }
        if !self.can_reuse_preferred_id(stable_id) {
            let id = self.create(node);
            return RecycledNodeInsertion::fresh(id, None);
        }

        self.insert_available_with_id(stable_id, node);
        RecycledNodeInsertion::reused(stable_id)
    }

    fn compact(&mut self) {
        if self.state.active_dense_loans > 0 {
            self.state.reconcile_orphaned_dense_loans();
        }
        let live_count = self.state.live_count;
        let tombstone_count = self.tombstone_count();
        let capacity = live_count + tombstone_count;
        if tombstone_count == 0 {
            self.prune_stable_generations();
            return;
        }
        if capacity > Self::EAGER_COMPACT_NODE_LEN && tombstone_count < live_count {
            return;
        }
        if tombstone_count >= live_count {
            if self.state.active_dense_loans > 0 {
                self.prune_stable_generations();
                return;
            }
            let state = &mut self.state;
            state
                .slabs
                .compact_all_slabs(&mut state.stable_index, &mut state.recycle_pools);
        }
        debug_assert_eq!(
            self.state.stable_index.live(),
            live_count,
            "every live node keeps one indexed slot through compaction",
        );
        self.prune_stable_generations();
    }

    fn take_recycled_node(&mut self, key: TypeId) -> Option<RecycledNode> {
        let pooled = self.state.recycle_pools.find_mut(&key)?.take()?;
        let (stable_id, shell, origin) = pooled.into_parts();
        let node = self.state.slabs.pooled_shell_into_boxed(shell)?;
        Some(RecycledNode::from_shell(stable_id, node, origin))
    }

    fn set_recycled_node_origin(&mut self, id: NodeId, origin: RecycleOrigin) {
        if !self.state.stable_index.set_origin(id, origin)
            && let Some(slot) = self.state.high_ids.get_mut(&id)
            && slot.node.is_some()
        {
            slot.origin = origin;
        }
    }

    fn seed_recycled_node_shell(&mut self, key: TypeId, node: &dyn Node) {
        self.seed_recycled_node_shell_impl(key, node);
    }

    fn record_fresh_recyclable_creation(&mut self, key: TypeId) {
        self.state.recycle_pools.pool_mut(key).note_fresh_creation();
    }

    fn clear_recycled_nodes(&mut self) {
        let state = &mut self.state;
        let next_stable_id = &mut state.next_stable_id;
        let stable_index = &mut state.stable_index;
        let high_ids = &mut state.high_ids;
        let slabs = &mut state.slabs;
        let mut alloc_warm_id = || {
            let stable_id = alloc_fresh_stable_id_parts(next_stable_id, high_ids);
            reserve_retired_generation_parts(stable_id, stable_index, high_ids);
            stable_id
        };
        for pool in state.recycle_pools.values_mut() {
            pool.end_pass(&mut alloc_warm_id, slabs);
        }
        self.prune_stable_generations();
        self.compact();
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "slow path for Applier impl")]
impl MemoryApplier {
    #[cold]
    #[inline(never)]
    fn bubble_node_slow(&mut self, id: NodeId, flags: u8, note: bool) -> Option<&mut dyn Node> {
        if let Some(slot) = self.state.stable_index.slot(id) {
            if note && self.state.bubble_passes.note_elsewhere(id, flags) {
                return None;
            }
            return self.state.slabs.node_mut(slot);
        }
        self.state
            .high_ids
            .get_mut(&id)
            .and_then(|slot| slot.node.as_deref_mut())
    }
}

#[inline]
pub(super) fn alloc_fresh_stable_id_parts(
    next_stable_id: &mut NodeId,
    high_ids: &HashMap<NodeId, HighIdSlot>,
) -> NodeId {
    let stable_id = *next_stable_id;
    if stable_id < MemoryApplier::HIGH_ID_THRESHOLD {
        *next_stable_id = stable_id.next();
        return stable_id;
    }
    alloc_fresh_high_id_parts(next_stable_id, high_ids)
}

#[cold]
#[inline(never)]
fn alloc_fresh_high_id_parts(
    next_stable_id: &mut NodeId,
    high_ids: &HashMap<NodeId, HighIdSlot>,
) -> NodeId {
    let mut candidate = *next_stable_id;
    while high_ids.contains_key(&candidate) {
        candidate = candidate.next();
    }
    *next_stable_id = candidate.next();
    candidate
}

pub(super) fn reserve_retired_generation_parts(
    stable_id: NodeId,
    stable_index: &mut StableIndex,
    high_ids: &mut HashMap<NodeId, HighIdSlot>,
) {
    if stable_id < MemoryApplier::HIGH_ID_THRESHOLD {
        stable_index.reserve_retired_generation(stable_id);
        return;
    }
    let slot = high_ids.entry(stable_id).or_default();
    if slot.generation == 0 {
        slot.generation = 1;
    }
}
