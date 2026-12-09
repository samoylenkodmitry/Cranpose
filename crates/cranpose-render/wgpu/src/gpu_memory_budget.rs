use crate::{
    frame::SurfaceAtlases,
    frame_graph::{TransientTexturePool, WgpuFrameGraphExecutor},
    layer_cache::LayerCache,
    offscreen::OffscreenPool,
    render::GpuRenderer,
};

// Share of a process's hard memory limit reserved for retained GPU textures:
// 113..177 MiB iOS keyboard extensions receive 14..22 MiB, scaling up to the
// desktop ceiling at 2 GiB.
const PROCESS_LIMIT_DIVISOR: u64 = 8;

const MAX_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

#[cfg(target_arch = "wasm32")]
pub(crate) const DEFAULT_BUDGET_BYTES: u64 = 128 * 1024 * 1024;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) const DEFAULT_BUDGET_BYTES: u64 = MAX_BUDGET_BYTES;

/// Total bytes the GPU renderer may retain across the layer cache, the
/// offscreen texture pool, the transient texture pool and idle surface atlases
/// together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuMemoryBudget {
    bytes: u64,
}

impl GpuMemoryBudget {
    /// Creates a shared GPU texture budget of `bytes`.
    pub const fn new(bytes: u64) -> Self {
        Self { bytes }
    }

    /// Derives a shared GPU texture budget from the platform's process memory
    /// limit in bytes.
    pub const fn from_process_limit(limit_bytes: u64) -> Self {
        let share = limit_bytes / PROCESS_LIMIT_DIVISOR;
        let bytes = if share > MAX_BUDGET_BYTES {
            MAX_BUDGET_BYTES
        } else {
            share
        };
        Self { bytes }
    }

    /// Returns the budget ceiling in bytes.
    pub const fn bytes(self) -> u64 {
        self.bytes
    }
}

impl Default for GpuMemoryBudget {
    fn default() -> Self {
        Self::new(DEFAULT_BUDGET_BYTES)
    }
}

// Trims idle pools first (which carry no valid pixels) and cached layers last
// so the combined retained texture bytes across all pools stay within `budget`.
pub(crate) fn enforce_shared_budget(
    budget: GpuMemoryBudget,
    layer_cache: &mut LayerCache,
    offscreen_pool: &mut OffscreenPool,
    transient_textures: &mut TransientTexturePool,
    surface_atlases: &mut SurfaceAtlases,
) {
    let limit = budget.bytes();
    layer_cache.set_budget_bytes(limit);
    offscreen_pool.set_budget_bytes(limit);
    transient_textures.set_budget_bytes(limit);

    let layer = layer_cache.bytes();
    let offscreen = offscreen_pool.estimated_bytes() as u64;
    let transient = transient_textures.estimated_bytes();
    let idle_atlases = surface_atlases.idle_bytes();
    let total = layer
        .saturating_add(offscreen)
        .saturating_add(transient)
        .saturating_add(idle_atlases);
    if total <= limit {
        return;
    }

    let mut excess = total - limit;
    if excess > 0 && offscreen > 0 {
        offscreen_pool.trim_to_bytes(offscreen.saturating_sub(excess));
        let freed = offscreen.saturating_sub(offscreen_pool.estimated_bytes() as u64);
        excess = excess.saturating_sub(freed);
    }
    if excess > 0 && transient > 0 {
        transient_textures.trim_to_bytes(transient.saturating_sub(excess));
        let freed = transient.saturating_sub(transient_textures.estimated_bytes());
        excess = excess.saturating_sub(freed);
    }
    if excess > 0 && idle_atlases > 0 {
        surface_atlases.trim_idle_to_bytes(idle_atlases.saturating_sub(excess));
        let freed = idle_atlases.saturating_sub(surface_atlases.idle_bytes());
        excess = excess.saturating_sub(freed);
    }
    if excess > 0 {
        layer_cache.trim_to_bytes(layer.saturating_sub(excess));
        layer_cache.discard_released();
        let remaining = limit
            .saturating_sub(layer_cache.bytes())
            .saturating_sub(offscreen_pool.estimated_bytes() as u64)
            .saturating_sub(transient_textures.estimated_bytes());
        surface_atlases.trim_idle_to_bytes(remaining);
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "shared GPU budget controls kept beside budget policy"
)]
impl TransientTexturePool {
    pub(crate) fn set_budget_bytes(&mut self, max_bytes: u64) {
        self.max_bytes = Some(max_bytes);
    }

    pub(crate) fn trim_to_bytes(&mut self, max_bytes: u64) {
        self.available
            .trim_to_bytes(max_bytes, |entry| entry.descriptor.estimated_bytes());
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "shared GPU budget enforcement kept beside budget policy"
)]
impl GpuRenderer {
    pub(crate) fn set_memory_budget(
        &mut self,
        budget: GpuMemoryBudget,
        executor: &mut WgpuFrameGraphExecutor,
    ) {
        enforce_shared_budget(
            budget,
            &mut self.layer_cache,
            self.effect_renderer.offscreen_pool_mut(),
            executor.transient_textures_mut(),
            &mut self.surface_atlases,
        );
    }

    pub(crate) fn remove_nodes(&mut self, nodes: &[cranpose_core::NodeId]) {
        self.layer_cache.remove_nodes(nodes);
        self.gates.remove_nodes(nodes);
    }

    pub(crate) fn end_frame_pools(&mut self, executor: &mut WgpuFrameGraphExecutor) {
        self.effect_renderer.end_frame();
        executor.end_transient_frame();
        self.depth_targets.end_frame();
        self.sampled_targets.end_frame();
        self.scene_pass.end_frame();
        self.surface_atlases.end_frame();
        self.set_memory_budget(self.layer_cache.shared_budget(), executor);
    }
}
