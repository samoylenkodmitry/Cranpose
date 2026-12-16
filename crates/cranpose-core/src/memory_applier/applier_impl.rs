use std::{any::TypeId, collections::BinaryHeap};

use super::{DenseSlot, MemoryApplier, typed_ops::NodeVirtuality};
use crate::{Applier, Node, NodeError, NodeId, RecycleOrigin, RecycledNode, RecycledNodeInsertion};

impl Applier for MemoryApplier {
    #[inline]
    fn as_memory_applier_mut(&mut self) -> Option<&mut MemoryApplier> {
        Some(self)
    }

    fn record_structural_change(&mut self, parent_id: NodeId) {
        if self.state.structural_change_parents.last() != Some(&parent_id) {
            self.state.structural_change_parents.push(parent_id);
        }
    }

    fn create(&mut self, node: Box<dyn Node>) -> NodeId {
        let stable_id = self.state.next_stable_id;
        self.state.next_stable_id = self.state.next_stable_id.next();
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

    #[inline]
    fn get_mut(&mut self, id: NodeId) -> Result<&mut dyn Node, NodeError> {
        if let Some(slot) = self.dense_slot(id) {
            return self
                .state
                .slabs
                .node_mut(slot)
                .ok_or(NodeError::Missing { id });
        }
        self.high_id_node_mut(id)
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
    }

    fn forget_bubble_passes(&mut self) {
        self.state.bubble_passes.forget();
    }

    fn bubble_passes_of(&mut self, id: NodeId) -> Option<u8> {
        self.resolve_node_index(id)
            .map(|index| self.state.bubble_passes.passed(index))
    }

    fn note_bubble_pass(&mut self, id: NodeId, flags: u8) -> bool {
        self.resolve_node_index(id)
            .is_some_and(|index| self.state.bubble_passes.note(index, flags))
    }

    fn bubble_node(&mut self, id: NodeId, flags: u8, note: bool) -> Option<&mut dyn Node> {
        let Some(index) = self.resolve_node_index(id) else {
            return self
                .state
                .high_ids
                .get_mut(&id)
                .and_then(|slot| slot.node.as_deref_mut());
        };
        if note && self.state.bubble_passes.note(index, flags) {
            return None;
        }
        let slot = *self.state.slots.get(index)?;
        self.state.slabs.node_mut(slot)
    }

    fn get_ref(&self, id: NodeId) -> Result<&dyn Node, NodeError> {
        Self::get_ref(self, id)
    }

    fn insert_recycled_node_or_create(
        &mut self,
        stable_id: NodeId,
        node: Box<dyn Node>,
    ) -> RecycledNodeInsertion {
        if self.contains_node_id(stable_id) {
            let id = self.create(node);
            return RecycledNodeInsertion::fresh(
                id,
                Some(NodeError::AlreadyExists { id: stable_id }),
            );
        }

        self.insert_available_with_id(stable_id, node);
        RecycledNodeInsertion::reused(stable_id)
    }

    fn compact(&mut self) {
        let live_count = self.state.live_count;
        let tombstone_count = self.state.slots.len().saturating_sub(live_count);
        if tombstone_count == 0 {
            return;
        }
        if self.state.slots.len() > Self::EAGER_COMPACT_NODE_LEN && tombstone_count < live_count {
            return;
        }
        let rehouse_live_nodes = tombstone_count >= live_count;
        let mut packed_slots = Vec::with_capacity(live_count);
        let mut packed_physical_stable_ids = Vec::with_capacity(live_count);
        let mut packed_warm_recycled_origins = Vec::with_capacity(live_count);

        for physical_id in 0..self.state.slots.len() {
            let slot = std::mem::replace(&mut self.state.slots[physical_id], DenseSlot::EMPTY);
            if slot.is_empty() {
                continue;
            }
            let stable_id = std::mem::replace(
                &mut self.state.physical_stable_ids[physical_id],
                Self::INVALID_STABLE_ID,
            );
            debug_assert_ne!(
                stable_id,
                Self::INVALID_STABLE_ID,
                "live physical slot must have a stable id",
            );
            let stable_id = Self::unpack_stable_id(stable_id);
            packed_slots.push(slot);
            packed_physical_stable_ids.push(Self::pack_stable_id(stable_id));
            packed_warm_recycled_origins
                .push(self.state.physical_warm_recycled_origins[physical_id]);
            self.state
                .stable_index
                .set_slot(stable_id, packed_slots.len() - 1);
        }

        if rehouse_live_nodes {
            self.state
                .slabs
                .compact_all_slabs(&mut packed_slots, &mut self.state.recycle_pools);
        }

        self.state.slots = packed_slots;
        self.state.physical_stable_ids = packed_physical_stable_ids;
        self.state.physical_warm_recycled_origins = packed_warm_recycled_origins;
        self.state.free_ids = BinaryHeap::new();
        debug_assert_eq!(
            self.state.stable_index.live(),
            live_count,
            "every live node keeps one indexed slot through compaction",
        );
        self.prune_stable_generations();
    }

    fn take_recycled_node(&mut self, key: TypeId) -> Option<RecycledNode> {
        let pooled = self.state.recycle_pools.get_mut(&key)?.take()?;
        let (stable_id, shell, origin) = pooled.into_parts();
        let node = self.state.slabs.pooled_shell_into_boxed(shell)?;
        Some(RecycledNode::from_shell(stable_id, node, origin))
    }

    fn set_recycled_node_origin(&mut self, id: NodeId, origin: RecycleOrigin) {
        if let Some(physical_id) = self.resolve_node_index(id) {
            self.state.physical_warm_recycled_origins[physical_id] = origin;
        } else if let Some(slot) = self.state.high_ids.get_mut(&id)
            && slot.node.is_some()
        {
            slot.origin = origin;
        }
    }

    fn seed_recycled_node_shell(&mut self, key: TypeId, node: &dyn Node) {
        self.seed_recycled_node_shell_impl(key, node);
    }

    fn record_fresh_recyclable_creation(&mut self, key: TypeId) {
        self.state
            .recycle_pools
            .entry(key)
            .or_default()
            .note_fresh_creation();
    }

    fn clear_recycled_nodes(&mut self) {
        let state = &mut *self.state;
        for pool in state.recycle_pools.values_mut() {
            pool.end_pass(&mut state.next_stable_id, &mut state.slabs);
        }
        self.prune_stable_generations();
        self.compact();
    }
}
