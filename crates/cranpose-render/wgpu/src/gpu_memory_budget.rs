use std::rc::Rc;

use cranpose_render_common::memory_budget::retained_texture_budget_bytes;

use crate::{
    frame::SurfaceAtlases,
    frame_graph::{TransientTexturePool, WgpuFrameGraphExecutor},
    layer_cache::LayerCache,
    offscreen::OffscreenPool,
    render::{GpuRenderer, ImageTextures, ShadowSurfaces},
};

#[cfg(target_arch = "wasm32")]
pub(crate) const DEFAULT_BUDGET_BYTES: u64 = 128 * 1024 * 1024;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) const DEFAULT_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

/// Shared retained texture ceiling in bytes across layer caches and shadow
/// surfaces together with offscreen pools and idle surface atlases.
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
        Self {
            bytes: retained_texture_budget_bytes(limit_bytes),
        }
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

fn trim_excess(excess: &mut u64, current: u64, trim: impl FnOnce(u64) -> u64) {
    if *excess > 0 && current > 0 {
        let after = trim(current.saturating_sub(*excess));
        *excess = excess.saturating_sub(current.saturating_sub(after));
    }
}

pub(crate) struct BudgetPools<'a> {
    pub(crate) layer_cache: &'a mut LayerCache,
    pub(crate) shadow_surfaces: &'a mut ShadowSurfaces,
    pub(crate) offscreen_pool: &'a mut OffscreenPool,
    pub(crate) transient_textures: &'a mut TransientTexturePool,
    pub(crate) surface_atlases: &'a mut SurfaceAtlases,
    pub(crate) images: &'a mut ImageTextures,
}

// Trims idle pools first. Drops cached images, shadow surfaces and layers next
// so retained texture bytes stay within `budget`.
pub(crate) fn enforce_shared_budget(budget: GpuMemoryBudget, mut pools: BudgetPools<'_>) {
    let limit = budget.bytes();
    pools.layer_cache.set_budget_bytes(limit);
    pools.shadow_surfaces.set_budget_bytes(limit);
    pools.offscreen_pool.set_budget_bytes(limit);
    pools.transient_textures.set_budget_bytes(limit);
    trim_over_shared_budget(limit, &mut pools);
}

fn trim_over_shared_budget(limit: u64, pools: &mut BudgetPools<'_>) {
    let layer = pools.layer_cache.bytes();
    let shadow_cache = pools.shadow_surfaces.bytes();
    let shadow_spares = pools.shadow_surfaces.spares_bytes();
    let offscreen = pools.offscreen_pool.estimated_bytes() as u64;
    let transient = pools.transient_textures.estimated_bytes();
    let idle_atlases = pools.surface_atlases.idle_bytes();
    let images = pools.images.bytes();
    let total = layer
        .saturating_add(shadow_cache)
        .saturating_add(shadow_spares)
        .saturating_add(offscreen)
        .saturating_add(transient)
        .saturating_add(idle_atlases)
        .saturating_add(images);
    if total <= limit {
        return;
    }
    trim_excess_pools(
        limit,
        total - limit,
        (
            layer,
            shadow_cache,
            shadow_spares,
            offscreen,
            transient,
            idle_atlases,
            images,
        ),
        pools,
    );
}

#[inline(never)]
fn trim_excess_pools(
    limit: u64,
    mut excess: u64,
    (layer, shadow_cache, shadow_spares, offscreen, transient, idle_atlases, images): (
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
        u64,
    ),
    pools: &mut BudgetPools<'_>,
) {
    trim_excess(&mut excess, offscreen, |target| {
        pools.offscreen_pool.trim_to_bytes(target);
        pools.offscreen_pool.estimated_bytes() as u64
    });
    trim_excess(&mut excess, transient, |target| {
        pools.transient_textures.trim_to_bytes(target);
        pools.transient_textures.estimated_bytes()
    });
    trim_excess(&mut excess, shadow_spares, |target| {
        pools.shadow_surfaces.trim_spares_to_bytes(target);
        pools.shadow_surfaces.spares_bytes()
    });
    trim_excess(&mut excess, idle_atlases, |target| {
        pools.surface_atlases.trim_idle_to_bytes(target);
        pools.surface_atlases.idle_bytes()
    });
    trim_excess(&mut excess, images, |target| {
        pools.images.trim_to_bytes(target);
        pools.images.bytes()
    });
    trim_excess(&mut excess, shadow_cache, |target| {
        pools.shadow_surfaces.trim_cache_to_bytes(target);
        pools.shadow_surfaces.bytes()
    });
    if excess > 0 {
        pools
            .layer_cache
            .trim_to_bytes(layer.saturating_sub(excess));
        pools.layer_cache.discard_released();
        let remaining = limit
            .saturating_sub(pools.layer_cache.bytes())
            .saturating_sub(pools.shadow_surfaces.bytes())
            .saturating_sub(pools.shadow_surfaces.spares_bytes())
            .saturating_sub(pools.offscreen_pool.estimated_bytes() as u64)
            .saturating_sub(pools.transient_textures.estimated_bytes())
            .saturating_sub(pools.images.bytes());
        pools.surface_atlases.trim_idle_to_bytes(remaining);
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
    fn budget_pools<'a>(&'a mut self, executor: &'a mut WgpuFrameGraphExecutor) -> BudgetPools<'a> {
        BudgetPools {
            layer_cache: &mut self.layer_cache,
            shadow_surfaces: &mut self.shadow_surfaces,
            offscreen_pool: self.effect_renderer.offscreen_pool_mut(),
            transient_textures: executor.transient_textures_mut(),
            surface_atlases: &mut self.surface_atlases,
            images: &mut self.images,
        }
    }

    pub(crate) fn set_memory_budget(
        &mut self,
        budget: GpuMemoryBudget,
        executor: &mut WgpuFrameGraphExecutor,
    ) {
        enforce_shared_budget(budget, self.budget_pools(executor));
    }

    pub(crate) fn remove_nodes(
        &mut self,
        nodes: &[cranpose_core::NodeId],
        executor: &mut WgpuFrameGraphExecutor,
    ) {
        self.layer_cache.remove_nodes(nodes);
        self.return_released_layer_targets(executor);
        self.layer_cache.discard_released();
        self.gates.remove_nodes(nodes);
        self.shadow_surfaces.remove_nodes(nodes);
    }

    pub(crate) fn return_released_layer_targets(&mut self, executor: &mut WgpuFrameGraphExecutor) {
        for (transient, target) in self.layer_cache.take_released() {
            match transient {
                Some(descriptor) => executor.return_cached_transient(descriptor, target),
                None => {
                    if let Some(target) = Rc::into_inner(target) {
                        self.effect_renderer.release_offscreen(target);
                    }
                }
            }
        }
    }

    pub(crate) fn end_frame_pools(&mut self, executor: &mut WgpuFrameGraphExecutor) {
        self.effect_renderer.end_frame();
        executor.end_transient_frame();
        self.depth_targets.end_frame();
        self.sampled_targets.end_frame();
        self.scene_pass.end_frame();
        self.surface_atlases.end_frame();
        self.images.end_frame();
        let limit = self.layer_cache.shared_budget().bytes();
        trim_over_shared_budget(limit, &mut self.budget_pools(executor));
    }
}
