use cranpose_ui_graphics::{BlendMode, RuntimeShader};

use super::{
    BLUR_TILE_MODES, CompositeVariant, EffectRenderer, ProjectiveVariant,
    blur_pipelines::{BlurPipeline, blur_family},
};
use crate::{
    fixed_pipeline::{FixedPipeline, FixedPipelineJobFactory},
    pipeline_records::PipelineRecords,
    render::PassDepth,
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "effect pipeline warm-ups in their file"
)]
impl EffectRenderer {
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn flush_pending_recorded_shaders(&mut self) {
        if self.shader_cache.has_pending_recorded_updates() {
            self.queue_recorded_updates();
        }
    }

    // Out of line: every frame asks, and updates arrive once or twice a launch.
    #[cfg(target_arch = "wasm32")]
    #[inline(never)]
    fn queue_recorded_updates(&mut self) {
        let sources: Vec<_> = framework_shader_sources().collect();
        self.shader_cache.flush_pending_recorded(&sources);
    }

    pub(crate) fn warm_recorded_shaders(&mut self, records: &PipelineRecords) {
        let records: Vec<_> = records.shaders.iter().map(|s| &s.entry).collect();
        let sources: Vec<_> = framework_shader_sources().collect();
        self.shader_cache.warm_recorded(&records, &sources);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn warm_first_screen_shaders(&mut self, records: &PipelineRecords) -> bool {
        let records: Vec<_> = records
            .shaders
            .iter()
            .filter(|s| s.first_screen)
            .map(|s| &s.entry)
            .collect();
        let sources: Vec<_> = framework_shader_sources().collect();
        self.shader_cache.warm_first_screen(&records, &sources)
    }

    /// Queues the recorded pipelines a stand-in drew the first frame for.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn warm_after_first_frame(&mut self) {
        self.shader_cache.queue_after_first_frame();
    }

    // Trusts the loaded driver cache with the shader pipelines `records` names
    // so a frame needing one builds it as a cache hit instead of a placeholder.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn trust_cached_shaders(&mut self, records: &PipelineRecords) {
        self.shader_cache
            .trust_cached(records.shaders.iter().map(|shader| &shader.entry));
    }

    // Hands `visit` each fixed effect pipeline with its pass depth and build job.
    // Composite blits come before blur, offset, and glass-interior pipelines so
    // Frame 0's base draws finish ahead of held effect pipelines.
    pub(crate) fn for_each_fixed(
        &self,
        device: &wgpu::Device,
        visit: &mut dyn FnMut(PassDepth, &FixedPipeline, FixedPipelineJobFactory<'_>),
    ) {
        for blend_mode in [BlendMode::SrcOver, BlendMode::Src, BlendMode::DstOut] {
            for variant in CompositeVariant::ALL {
                visit(
                    variant.depth,
                    self.blit_pipeline_target(blend_mode, variant).0,
                    &|| self.blit_pipeline_job(device, blend_mode, variant),
                );
            }
            for variant in ProjectiveVariant::all() {
                visit(
                    variant.composite.depth,
                    self.projective_pipeline_target(blend_mode, variant).0,
                    &|| self.projective_pipeline_job(device, blend_mode, variant),
                );
            }
        }
        let blurs = (0..BLUR_TILE_MODES.len())
            .flat_map(blur_family)
            .chain([BlurPipeline::Mean]);
        for blur in blurs {
            visit(PassDepth::Off, self.blurs.resource(blur), &|| {
                self.blurs.job(device, blur)
            });
        }
        visit(PassDepth::Off, &self.offset_pipeline, &|| {
            self.offset_pipeline_job(device)
        });
        for (pipeline, job) in self.glass_interior.jobs(device) {
            visit(PassDepth::Off, pipeline, &job);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn effect_pipeline_slots(&self) -> Vec<usize> {
        let mut slots: Vec<usize> = (0..BLUR_TILE_MODES.len())
            .flat_map(blur_family)
            .chain([BlurPipeline::Mean])
            .map(|blur| self.blurs.resource(blur).slot_addr())
            .collect();
        slots.push(self.offset_pipeline.slot_addr());
        slots.extend(
            self.glass_interior
                .pipelines()
                .map(FixedPipeline::slot_addr),
        );
        slots
    }

    pub(crate) fn warm_shaders(&mut self, shaders: &[RuntimeShader]) {
        for shader in shaders {
            self.shader_cache.warm(shader);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn framework_shader_sources() -> impl Iterator<Item = &'static str> {
    cranpose_ui_graphics::BUILTIN_RUNTIME_SHADER_SOURCES
        .into_iter()
        .chain([cranpose_ui_graphics::framework_shaders::GPU_TEXT_BRUSH_EFFECT_WGSL])
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn framework_shader_sources() -> impl Iterator<Item = &'static str> {
    use cranpose_ui_graphics::runtime_shader_registry as registry;

    registry::GPU_TEXT_BRUSH_EFFECT.register();
    registry::registered_runtime_shader_sources().into_iter()
}
