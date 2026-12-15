use std::rc::Rc;

use cranpose_render_common::memory_budget::retained_texture_budget_bytes;

use crate::{
    frame::SurfaceAtlases,
    frame_graph::{TransientTexturePool, WgpuFrameGraphExecutor},
    layer_cache::LayerCache,
    offscreen::OffscreenPool,
    render::{GpuRenderer, ShadowSurfaces},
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

// Trims idle pools first. Drops cached shadow surfaces and layers next so
// retained texture bytes stay within `budget`.
pub(crate) fn enforce_shared_budget(
    budget: GpuMemoryBudget,
    layer_cache: &mut LayerCache,
    shadow_surfaces: &mut ShadowSurfaces,
    offscreen_pool: &mut OffscreenPool,
    transient_textures: &mut TransientTexturePool,
    surface_atlases: &mut SurfaceAtlases,
) {
    let limit = budget.bytes();
    layer_cache.set_budget_bytes(limit);
    shadow_surfaces.set_budget_bytes(limit);
    offscreen_pool.set_budget_bytes(limit);
    transient_textures.set_budget_bytes(limit);
    trim_over_shared_budget(
        limit,
        layer_cache,
        shadow_surfaces,
        offscreen_pool,
        transient_textures,
        surface_atlases,
    );
}

fn trim_over_shared_budget(
    limit: u64,
    layer_cache: &mut LayerCache,
    shadow_surfaces: &mut ShadowSurfaces,
    offscreen_pool: &mut OffscreenPool,
    transient_textures: &mut TransientTexturePool,
    surface_atlases: &mut SurfaceAtlases,
) {
    let layer = layer_cache.bytes();
    let shadow_cache = shadow_surfaces.bytes();
    let shadow_spares = shadow_surfaces.spares_bytes();
    let offscreen = offscreen_pool.estimated_bytes() as u64;
    let transient = transient_textures.estimated_bytes();
    let idle_atlases = surface_atlases.idle_bytes();
    let total = layer
        .saturating_add(shadow_cache)
        .saturating_add(shadow_spares)
        .saturating_add(offscreen)
        .saturating_add(transient)
        .saturating_add(idle_atlases);
    if total <= limit {
        return;
    }

    let mut excess = total - limit;
    trim_excess(&mut excess, offscreen, |target| {
        offscreen_pool.trim_to_bytes(target);
        offscreen_pool.estimated_bytes() as u64
    });
    trim_excess(&mut excess, transient, |target| {
        transient_textures.trim_to_bytes(target);
        transient_textures.estimated_bytes()
    });
    trim_excess(&mut excess, shadow_spares, |target| {
        shadow_surfaces.trim_spares_to_bytes(target);
        shadow_surfaces.spares_bytes()
    });
    trim_excess(&mut excess, idle_atlases, |target| {
        surface_atlases.trim_idle_to_bytes(target);
        surface_atlases.idle_bytes()
    });
    trim_excess(&mut excess, shadow_cache, |target| {
        shadow_surfaces.trim_cache_to_bytes(target);
        shadow_surfaces.bytes()
    });
    if excess > 0 {
        layer_cache.trim_to_bytes(layer.saturating_sub(excess));
        layer_cache.discard_released();
        let remaining = limit
            .saturating_sub(layer_cache.bytes())
            .saturating_sub(shadow_surfaces.bytes())
            .saturating_sub(shadow_surfaces.spares_bytes())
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
            &mut self.shadow_surfaces,
            self.effect_renderer.offscreen_pool_mut(),
            executor.transient_textures_mut(),
            &mut self.surface_atlases,
        );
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
        trim_over_shared_budget(
            self.layer_cache.shared_budget().bytes(),
            &mut self.layer_cache,
            &mut self.shadow_surfaces,
            self.effect_renderer.offscreen_pool_mut(),
            executor.transient_textures_mut(),
            &mut self.surface_atlases,
        );
    }
}
