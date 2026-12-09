#[doc(hidden)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DebugCpuAllocationStats {
    pub scene_graph_node_count: usize,
    pub scene_graph_heap_bytes: usize,
    /// The bytes that the frame scenes kept for the next frames hold: their
    /// layer tables, lists of records shown, banks and the banks' pooled
    /// shadow recorders, with the recorders' tables. A frame's scenes in
    /// flight on another thread are not counted.
    pub frame_scenes_bytes: usize,
    /// The frame scenes the calling thread has built, each with a bank on
    /// the heap. A renderer that draws on that thread builds one for each
    /// frame in flight and one for its blurred shadows, then reuses them.
    pub frame_scenes_built: u64,
    pub scene_hits: cranpose_render_common::graph_scene::HitStorage,
    pub text_renderer_pool_len: usize,
    pub text_renderer_pool_cap: usize,
    pub image_texture_cache_len: usize,
    pub image_texture_cache_cap: usize,
    pub run_arena_staging_bytes: usize,
    pub run_store_bytes: usize,
    pub run_store_runs: usize,
    pub scratch_image_vertices_cap: usize,
    pub scratch_image_indices_cap: usize,
    pub scratch_image_cmds_cap: usize,
    pub scratch_glyph_instances_cap: usize,
    pub layer_cache_len: usize,
    pub layer_cache_bytes: u64,
    pub producer_damage_allocations: u64,
    pub render_damage_allocations: u64,
    pub retained_metadata_bytes: usize,
}
