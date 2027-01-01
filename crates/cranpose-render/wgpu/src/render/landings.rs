// What a frame does once pipelines that earlier frames waited for land.

use cranpose_render_common::raster_cache::LayerRasterCacheKey;
use smallvec::SmallVec;
use web_time::{Duration, Instant};

use super::GpuRenderer;
use crate::{
    frame::StandInMark,
    frame_packet::FramePacket,
    layer_cache::Retained,
    pending_pipelines::{DeferredFills, InterimRetention, PendingPipeline, RetainedPixels},
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "pipeline landings in their file"
)]
impl GpuRenderer {
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn flush_pending_recorded_shaders(&mut self) {
        self.effect_renderer.flush_pending_recorded_shaders();
    }

    // Starts a frame whose fresh fills follow `packet`'s limit: once a
    // pipeline a placeholder waited for has landed, the retained layers whose
    // awaited pipelines have landed are dropped.
    pub(super) fn begin_kept_frame(&mut self, packet: &FramePacket) -> StandInMark {
        #[cfg(target_arch = "wasm32")]
        self.effect_renderer.flush_pending_recorded_shaders();
        let limit = packet.fresh_fill_limit;
        self.layer_cache.fills.begin_frame();
        self.layer_cache.fills.set_limit(limit);
        #[cfg(not(target_arch = "wasm32"))]
        if self.has_warm_shader_cache() {
            self.layer_cache.fills.enable_prebuilt_budget();
        }
        self.layer_cache
            .set_limit_budget(limit, packet.memory_budget);
        self.pipelines.drew_placeholder.set(false);
        self.pipelines.stand_ins.clear_frame_log();
        self.pipelines.start_landing_frame();
        self.effect_renderer.clear_skipped_pending();
        let landing = self
            .pipelines
            .take_landing_at_frame_start(packet.culled_landings);
        if landing.any_landed {
            self.drop_kept_drawing(landing.deferred, landing.live_epoch);
        }
        self.stand_in_mark()
    }

    // Whether compiled runtime shader pipelines are already available without
    // cold compilation (offline Metal binary archive, loaded driver cache with
    // recorded shaders, or completed requested warm-ups in this session).
    #[cfg(not(target_arch = "wasm32"))]
    fn has_warm_shader_cache(&self) -> bool {
        self.effect_renderer.shader_cache.has_cached_shaders()
            || crate::pipeline_disk_cache::prebuilt_metal_archive_active(&self.device)
            || (!self.pipelines.compiling() && self.pipelines.recorder.has_warmed_shaders())
            || (self.pipelines.has_released_barrier() && !self.pipelines.barrier_active())
    }

    /// Counts the landing of pipelines the browser compiled in the
    /// background, whose draws earlier frames left out: the next frame drops
    /// what those frames drew and kept, the layers and the blurred shadows.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn background_pipelines_landed(&mut self) {
        self.pipelines.compiler.read_landed(&self.device);
    }

    // The stand-ins drawn so far: a layer drawn while the mark moved may
    // hold one.
    pub(crate) fn stand_in_mark(&self) -> StandInMark {
        StandInMark {
            count: self.pipelines.stand_ins.drawn()
                + self.effect_renderer.skipped_draws()
                + self.layer_cache.interim_reads()
                + self.shadow_surfaces.interim_reads()
                + self.frame_txn.interim_reads(),
            pipelines_len: self.pipelines.stand_ins.pending_len(),
            skipped_len: self.effect_renderer.skipped_pending_len(),
        }
    }

    // Pending pipelines drawn since `mark`, or `Final` when none ran.
    pub(crate) fn retained_pixels_since(&self, mark: StandInMark) -> RetainedPixels {
        let now = self.stand_in_mark();
        if now.count == mark.count {
            return RetainedPixels::Final;
        }
        let mut deps: SmallVec<[PendingPipeline; 2]> = SmallVec::new();
        self.pipelines
            .stand_ins
            .extend_pending_since(mark.pipelines_len, &mut deps);
        self.effect_renderer
            .extend_skipped_pending_since(mark.skipped_len, &mut deps);
        if deps.is_empty() {
            RetainedPixels::any_landing()
        } else {
            RetainedPixels::from_deps(deps)
        }
    }

    // Reads a cached layer (including entries staged by the current frame) and
    // propagates any pending pipelines its interim pixels still wait on.
    pub(crate) fn cached_layer(&mut self, key: &LayerRasterCacheKey) -> Option<&Retained> {
        let retained = match self.frame_txn.staged_layer(key) {
            Some(staged) => staged?,
            None => self.layer_cache.get(key)?,
        };
        if retained.pixels.is_interim() {
            self.pipelines.note_interim_read(
                &self.frame_stats,
                retained.pixels.deps(),
                retained.area(),
            );
        }
        Some(retained)
    }

    // Drops only the kept layers and blurred shadows whose awaited pipelines
    // have landed or were cancelled by a worker-spawn rollback.
    fn drop_kept_drawing(&mut self, deferred: DeferredFills, live_epoch: u64) {
        self.layer_cache.drop_landed(deferred, live_epoch);
        self.shadow_surfaces.drop_landed(deferred, live_epoch);
        let retention = if self.layer_cache.has_interim() || self.shadow_surfaces.has_interim() {
            InterimRetention::Retained
        } else {
            InterimRetention::Empty
        };
        self.pipelines.stand_ins.sync_kept(retention);
    }

    /// Queues every pipeline the cache file records, as the first frame of
    /// an updated build does, and returns whether any is left to build: for
    /// a renderer that prepares an app's pipelines without drawing.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn prepare_recorded(&mut self) -> bool {
        let batch_guard = self.pipelines.compiler.enter_frame();
        self.effect_renderer.warm_after_first_frame();
        if let Some(records) = self.pipelines.recent_after_update.take() {
            self.warm_recent(&records);
        }
        self.warm_requested_shaders();
        drop(batch_guard);
        let _: bool = self.pipelines.compiler.start_pending_off_frame();
        self.pipelines.compiling()
    }

    pub(crate) fn needs_frame_warmup(&self) -> bool {
        if self.layer_cache.paintings.at_work() {
            return true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.pipelines.barrier_active() {
            return self.pipelines.placeholder_awaits_frame()
                || self.warmup_due_in() == Some(Duration::ZERO);
        }
        #[cfg(target_arch = "wasm32")]
        let submit_retry = self.frame_txn.retry_needed() || self.frame_txn.deferred_ready_to_draw();
        #[cfg(not(target_arch = "wasm32"))]
        let submit_retry = false;
        submit_retry
            || self.history.warming_up()
            || self.pipelines.placeholder_awaits_frame()
            || self.layer_cache.disk.awaits_frame()
            || self.warmup_due_in() == Some(Duration::ZERO)
    }

    // Whether the frame it needs draws a pipeline that landed or a fill held
    // back.
    pub(crate) fn warmup_draws(&self) -> bool {
        self.pipelines.placeholder_awaits_frame() || self.warmup_due_in() == Some(Duration::ZERO)
    }

    // Builds ahead of the first frame the shapes, fixed pipelines, and
    // built-in runtime shaders named by the recorded first screen nearest
    // `viewport` (on WebGPU via `createRenderPipelineAsync`).
    pub(crate) fn build_first_screen(&mut self, records: &[u8], viewport: (u32, u32)) {
        let records = crate::pipeline_records::decode_first_screen(
            records,
            self.pipelines.adapter_backend,
            viewport,
        );
        for shape in &records.shapes {
            if let Some(key) = super::PackedShapeKey::unpack(shape.entry) {
                self.pipelines.shape_pipelines.build_ahead(key);
            }
        }
        self.for_each_fixed_pipeline(&mut |_, pipeline, job| {
            if records
                .fixed
                .iter()
                .any(|fixed| fixed.entry == pipeline.label())
            {
                pipeline.build_ahead(
                    &self.pipelines.recorder,
                    self.pipelines.adapter_backend,
                    job,
                );
            }
        });
        let shaders: Vec<_> = records.shaders.iter().map(|shader| &shader.entry).collect();
        let sources: Vec<_> = crate::effect_renderer::framework_shader_sources().collect();
        self.effect_renderer
            .shader_cache
            .build_first_screen_ahead(&shaders, &sources);
    }

    // Queues visited-screen records on the warm-up lane for idle compilation.
    pub(crate) fn warm_visited(&mut self, records: &[u8]) {
        let mut records =
            crate::pipeline_records::decode_visited(records, self.pipelines.adapter_backend);
        let learned = std::mem::take(&mut records.draw_costs);
        self.effect_renderer.shader_cache.resume_draw_costs(learned);
        if records.shapes.is_empty() && records.shaders.is_empty() && records.fixed.is_empty() {
            return;
        }
        self.warm_recent(&records);
    }

    // How long until a fill the fresh fill limit held back may be drawn.
    pub(crate) fn warmup_due_in(&self) -> Option<Duration> {
        let due = self.layer_cache.fills.due()?;
        Some(due.saturating_duration_since(Instant::now()))
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "landing barrier coordination lives in landings"
)]
impl super::RendererPipelines {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn hold_effects_for_first_screen(&self, fixed_effect_slots: Vec<usize>) {
        if let Some(landing) = &self.landing {
            landing.hold_effects_for_first_screen(fixed_effect_slots);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn barrier_active(&self) -> bool {
        self.landing
            .as_ref()
            .is_some_and(|landing| landing.barrier_active())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn has_released_barrier(&self) -> bool {
        self.landing
            .as_ref()
            .is_some_and(|landing| landing.has_released_barrier())
    }

    pub(crate) fn settle_first_screen(&self) {
        self.recorder.settle_first_screen();
        #[cfg(target_arch = "wasm32")]
        self.compiler.begin_recording();
    }

    // Marks that this frame showed stand-ins or placeholders; the landing
    // barrier is armed once at frame end in `arm_awaited_landing`.
    pub(crate) fn await_landing_over_stand_ins(&self) {
        self.drew_placeholder.set(true);
        self.recorder.hold_first_screen();
    }

    // Arms the landing barrier once the frame has collected every compiling
    // pipeline it stood in for, so one frame follows all of them instead of
    // one for each, and what the frame left out appears together.
    pub(super) fn arm_awaited_landing(
        &self,
        effects: &crate::effect_renderer::EffectRenderer,
        update: crate::pipeline_compiler::BarrierUpdate,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(landing) = &self.landing {
            #[cfg(feature = "test-support")]
            crate::pipeline_compiler::CompileHoldPoint::FrameEnd.wait();
            let mut deps = Vec::new();
            self.stand_ins.extend_frame_pending(&mut deps);
            effects.extend_all_skipped_pending(&mut deps);
            if deps.iter().any(PendingPipeline::hides_frame) {
                // The window shows its background until the output conversion
                // lands, so nothing on it can change piece by piece: the
                // frame does not wait for the rest of its batch.
                landing.await_since(self.built_at_frame_start);
                return;
            }
            let had_deferred = deps.iter().any(PendingPipeline::is_deferred_fill);
            deps.retain(|dep| !dep.is_deferred_fill() && !dep.is_any_landing());
            if !deps.is_empty() {
                landing.await_barrier(
                    deps,
                    self.compiler.live_epoch(),
                    self.built_at_frame_start,
                    update,
                );
            } else if update == crate::pipeline_compiler::BarrierUpdate::Merge
                && landing.barrier_active()
            {
                // Frame kept stand-ins from an earlier draw (e.g. Repaint::Nothing or
                // partial damage): preserve the active barrier until its full batch lands.
            } else if had_deferred {
                if !landing.barrier_active() {
                    landing.clear_await();
                }
            } else if !landing.barrier_active() {
                landing.await_since(self.built_at_frame_start);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (effects, update);
    }

    fn start_landing_frame(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(landing) = &self.landing {
            landing.start_frame();
        }
    }

    pub(super) fn clear_awaited_landing(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(landing) = &self.landing {
            landing.clear_await();
        }
    }
}
