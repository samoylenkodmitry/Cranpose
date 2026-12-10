#[cfg(not(target_arch = "wasm32"))]
use crate::render::GpuRenderer;
use crate::{
    pending_pipelines::PendingPipeline,
    pipeline_compiler::CompileLane,
    render::{GlyphQuads, PassDepth, RendererPipelines},
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "startup and lazy stand-in warm-up methods live in their own module"
)]
impl RendererPipelines {
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(super) fn live_epoch_for(&self, kept: bool) -> u64 {
        if kept {
            self.compiler.live_epoch()
        } else {
            self.stand_ins.last_live_epoch()
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn needs_background_start(&self) -> bool {
        self.compiler.has_start_pending()
            || (self.device_cache.has_watcher()
                && !self.compiler.has_live_worker()
                && crate::pipeline_persist::has_dirty_dormant())
    }

    #[inline]
    pub(crate) fn glyph_lane(
        &self,
        depth: PassDepth,
        quads: GlyphQuads,
        default: CompileLane,
    ) -> CompileLane {
        #[cfg(not(target_arch = "wasm32"))]
        if depth == PassDepth::Off && matches!(quads, GlyphQuads::Aligned | GlyphQuads::Plain) {
            return CompileLane::StandIn;
        }
        #[cfg(target_arch = "wasm32")]
        let _: (PassDepth, GlyphQuads) = (depth, quads);
        default
    }

    // Returns `stand_in` when the instant pipeline is ready for `depth`, or
    // lazily queues the depth-off instant stand-in when a composite misses.
    #[inline]
    pub(crate) fn take_composite_stand_in(
        &self,
        depth: PassDepth,
        stand_in: Option<PendingPipeline>,
    ) -> Option<PendingPipeline> {
        let waiting = stand_in?;
        if self.has_instant_stand_in(depth) {
            return Some(waiting);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if depth == PassDepth::Off {
            self.queue_instant_stand_in(PassDepth::Off);
        }
        None
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[cold]
    pub(super) fn queue_mesh_stand_in(&self, depth: PassDepth) {
        let lane = match depth {
            PassDepth::Off => CompileLane::StandIn,
            PassDepth::On => CompileLane::Demanded,
        };
        self.mesh_pipelines[depth.index()].queue(
            &self.compiler,
            lane,
            self.adapter_backend,
            crate::mesh_fallback::mesh_pipeline_job(
                &self.device,
                self.pipeline_cache.clone(),
                self.composition_format,
                depth,
            ),
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[cold]
    pub(crate) fn queue_instant_stand_in(&self, depth: PassDepth) {
        let lane = match depth {
            PassDepth::Off => CompileLane::StandIn,
            PassDepth::On => CompileLane::Demanded,
        };
        self.instant.pipeline(depth).queue(
            &self.compiler,
            lane,
            self.adapter_backend,
            self.instant.job(
                &self.device,
                self.pipeline_cache.clone(),
                self.composition_format,
                depth,
            ),
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn warm_instant_tier_for_records(
        &self,
        records: &crate::pipeline_records::PipelineRecords,
    ) {
        if records.shapes.iter().any(|shape| shape.first_screen) {
            self.queue_mesh_stand_in(PassDepth::Off);
        }
        let needs_instant = records.fixed.iter().any(|fixed| {
            fixed.first_screen
                && (fixed.entry.starts_with("image/src-over")
                    || fixed.entry.starts_with("glyph/atlas/turned")
                    || fixed.entry.starts_with("shadow/rrect")
                    || fixed.entry.starts_with("effect/blit-src-over")
                    || fixed.entry.starts_with("effect/projective-src-over"))
        });
        if needs_instant {
            self.queue_instant_stand_in(PassDepth::Off);
        }
        for quads in [GlyphQuads::Aligned, GlyphQuads::Plain] {
            let resource = self.glyph_atlas_pipeline_resource(PassDepth::Off, quads);
            if records
                .fixed
                .iter()
                .any(|fixed| fixed.first_screen && fixed.entry == resource.label())
            {
                resource.queue(
                    &self.compiler,
                    CompileLane::StandIn,
                    self.adapter_backend,
                    self.glyph_atlas_pipeline_job(PassDepth::Off, quads),
                );
            }
        }
    }
}

pub(super) fn warm_trig_if_recorded(
    fill: &crate::arc_trig_fill::ArcTrigFill,
    first_screen: &[u64],
    compiler: &crate::pipeline_compiler::PipelineCompiler,
) {
    if first_screen.contains(&crate::arc_trig_fill::FIRST_SCREEN_KEY) {
        fill.warm(compiler);
    }
}

pub(super) fn shape_keys_from_first_screen(
    first_screen: Vec<u64>,
) -> impl Iterator<Item = crate::render::ShapePipelineKey> {
    first_screen
        .into_iter()
        .filter(|&bits| bits != crate::arc_trig_fill::FIRST_SCREEN_KEY)
        .filter_map(crate::render::ShapePipelineKey::from_bits)
}

// The shape pipelines this build's launches drew, which its driver cache
// holds when it loaded.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn recorded_shape_keys(
    records: &crate::pipeline_records::PipelineRecords,
) -> impl Iterator<Item = crate::render::ShapePipelineKey> + '_ {
    records
        .shapes
        .iter()
        .map(|shape| shape.entry)
        .filter(|&bits| bits != crate::arc_trig_fill::FIRST_SCREEN_KEY)
        .filter_map(crate::render::ShapePipelineKey::from_bits)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn first_screen_shape_keys(
    records: &crate::pipeline_records::PipelineRecords,
) -> Vec<u64> {
    records
        .shapes
        .iter()
        .filter(|shape| shape.first_screen)
        .map(|shape| shape.entry)
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
#[expect(
    clippy::multiple_inherent_impl,
    reason = "off-frame launcher lives beside warm-up logic"
)]
impl GpuRenderer {
    pub(super) fn finish_init(
        &mut self,
        records: &crate::pipeline_records::PipelineRecords,
        first_screen_pipelines: crate::pipeline_disk_cache::FirstScreenPipelines,
        setup_guard: crate::pipeline_compiler::FrameGuard,
        workers: crate::gpu_target::StartupWorkers,
    ) {
        self.pipelines.recorder.note_previous_records(
            !records.shapes.is_empty() || !records.shaders.is_empty() || !records.fixed.is_empty(),
        );
        self.warm_first_screen(records, first_screen_pipelines);
        self.warm_requested_shaders();
        drop(setup_guard);
        if matches!(workers, crate::gpu_target::StartupWorkers::StartNow) {
            let started = self.pipelines.compiler.start_pending_off_frame();
            #[cfg(not(target_arch = "wasm32"))]
            if !started
                && first_screen_pipelines
                    == crate::pipeline_disk_cache::FirstScreenPipelines::Cached
            {
                crate::pipeline_compiler::clear_parsed_shaders_if_all_idle();
            }
            #[cfg(target_arch = "wasm32")]
            let _ = started;
        }
    }

    pub(crate) fn start_pending_background_work(&self) {
        let worker_alive = self.pipelines.compiler.start_pending_off_frame();
        if !worker_alive
            && self.pipelines.device_cache.has_watcher()
            && crate::pipeline_persist::has_dirty_dormant()
        {
            crate::pipeline_persist::activate_dormant_off_frame();
        }
    }
}
