use super::GpuRenderer;
use crate::{frame_graph::WgpuFrameGraphExecutor, offscreen::COMPOSITION_BYTES_PER_PIXEL};

#[expect(clippy::multiple_inherent_impl, reason = "pool sizes in their file")]
impl GpuRenderer {
    // Notes the sizes of the caches and pools the frame left.
    pub(super) fn record_pool_sizes(&self, executor: &WgpuFrameGraphExecutor) {
        let stats = &self.frame_stats;
        stats.layer_cache_size.set(self.layer_cache.len() as u32);
        self.frame_stats
            .layer_cache_bytes
            .set(self.layer_cache.bytes());
        self.frame_stats.offscreen_pool_size.set(
            self.effect_renderer
                .retained_offscreen_count()
                .saturating_add(executor.retained_texture_count())
                .saturating_add(self.surface_atlases.len())
                .saturating_add(usize::from(self.composition_target.is_some())) as u32,
        );
        self.frame_stats.offscreen_pool_bytes.set(
            (self.effect_renderer.retained_offscreen_bytes() as u64)
                .saturating_add(executor.retained_texture_bytes())
                .saturating_add(self.surface_atlases.bytes())
                .saturating_add(self.composition_target.as_ref().map_or(0, |target| {
                    u64::from(target.target.width)
                        .saturating_mul(u64::from(target.target.height))
                        .saturating_mul(COMPOSITION_BYTES_PER_PIXEL)
                })),
        );
        self.shadow_surfaces.record_bytes(&self.frame_stats);
        self.text.record_cache_sizes(&self.frame_stats);
        self.frame_stats
            .image_cache_size
            .set(self.images.len() as u32);
    }
}
