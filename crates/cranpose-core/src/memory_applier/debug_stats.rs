use super::MemoryApplier;
use crate::NodeId;

/// Sizes of a [`MemoryApplier`]'s tables, for leak and memory checks. A `_len` field counts entries
/// and a `_cap` field the capacity reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MemoryApplierDebugStats {
    /// The id that the next created node gets.
    pub next_stable_id: NodeId,
    /// Live nodes.
    pub nodes_len: usize,
    /// Slots in the dense node table, both live and free.
    pub nodes_cap: usize,
    /// Entries in the table that gives each slot its stable id.
    pub physical_stable_ids_len: usize,
    /// Capacity reserved for the stable ids of table slots.
    pub physical_stable_ids_cap: usize,
    /// Live entries in the index from stable ids to table slots.
    pub stable_to_physical_len: usize,
    /// Capacity reserved for the index from stable ids to table slots.
    pub stable_to_physical_cap: usize,
    /// Stable ids that carry a generation counter.
    pub stable_generations_len: usize,
    /// Capacity reserved for the generation counters of stable ids.
    pub stable_generations_cap: usize,
    /// Dense table slots free for reuse.
    pub free_ids_len: usize,
    /// Capacity reserved for the free slot ids.
    pub free_ids_cap: usize,
    /// Nodes stored under ids too high for the dense table.
    pub high_id_nodes_len: usize,
    /// Capacity reserved for the high-id nodes.
    pub high_id_nodes_cap: usize,
    /// Generation counters kept for high-id nodes.
    pub high_id_generations_len: usize,
    /// Capacity reserved for the generations of high-id nodes.
    pub high_id_generations_cap: usize,
    /// Node types that have recycled nodes pooled.
    pub recycled_type_count: usize,
    /// Capacity reserved for the pools of recycled nodes.
    pub recycled_type_cap: usize,
    /// Pooled recycled nodes of all types.
    pub recycled_node_count: usize,
    /// Capacity reserved for the pooled recycled nodes.
    pub recycled_node_capacity: usize,
    /// Nodes recycled through the warm path, both live and pooled.
    pub warm_recycled_node_id_count: usize,
    /// Capacity reserved for the warm recycled nodes.
    pub warm_recycled_node_id_capacity: usize,
}

impl MemoryApplierDebugStats {
    pub(super) fn from_applier(applier: &MemoryApplier) -> Self {
        Self {
            next_stable_id: applier.state.next_stable_id,
            nodes_len: applier.len(),
            nodes_cap: applier.state.slots.len(),
            physical_stable_ids_len: applier.state.physical_stable_ids.len(),
            physical_stable_ids_cap: applier.state.physical_stable_ids.capacity(),
            stable_to_physical_len: applier.state.stable_index.live(),
            stable_to_physical_cap: applier.state.stable_index.capacity(),
            stable_generations_len: applier.state.stable_index.occupied(),
            stable_generations_cap: applier.state.stable_index.capacity(),
            free_ids_len: applier.state.free_ids.len(),
            free_ids_cap: applier.state.free_ids.capacity(),
            high_id_nodes_len: applier.high_id_nodes().count(),
            high_id_nodes_cap: applier.state.high_ids.capacity(),
            high_id_generations_len: applier.state.high_ids.len(),
            high_id_generations_cap: applier.state.high_ids.capacity(),
            recycled_type_count: applier
                .state
                .recycle_pools
                .values()
                .filter(|pool| pool.len() > 0)
                .count(),
            recycled_type_cap: applier.state.recycle_pools.capacity(),
            recycled_node_count: applier.total_recycled_node_count(),
            recycled_node_capacity: applier.total_recycled_node_capacity(),
            warm_recycled_node_id_count: applier.total_warm_recycled_node_id_count(),
            warm_recycled_node_id_capacity: applier.total_warm_recycled_node_id_capacity(),
        }
    }
}
