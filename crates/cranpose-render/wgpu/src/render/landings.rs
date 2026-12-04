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
    // Starts a frame whose fresh fills follow `packet`'s limit: once a
    // pipeline a placeholder waited for has landed, the retained layers whose
    // awaited pipelines have landed are dropped.
    pub(super) fn begin_kept_frame(&mut self, packet: &FramePacket) -> StandInMark {
        let limit = packet.fresh_fill_limit;
        self.layer_cache.fills.set_limit(limit);
        self.layer_cache
            .set_idle_floor(limit.map_or(0, |limit| limit.idle_bytes));
        self.pipelines.drew_placeholder.set(false);
        self.pipelines.stand_ins.clear_frame_log();
        self.effect_renderer.clear_skipped_pending();
        let landing = self
            .pipelines
            .take_landing_at_frame_start(packet.culled_landings);
        if landing.any_landed {
            self.drop_kept_drawing(landing.deferred);
        }
        self.stand_in_mark()
    }

    /// Counts the landing of pipelines the browser compiled in the
    /// background, whose draws earlier frames left out: the next frame drops
    /// what those frames drew and kept, the layers and the blurred shadows.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn background_pipelines_landed(&mut self) {
        self.pipelines.compiler.note_landing();
    }

    // The stand-ins drawn so far: a layer drawn while the mark moved may
    // hold one.
    pub(crate) fn stand_in_mark(&self) -> StandInMark {
        StandInMark {
            count: self.pipelines.stand_ins.drawn()
                + self.effect_renderer.skipped_draws()
                + self.layer_cache.interim_reads()
                + self.shadow_surfaces.interim_reads(),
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

    // Reads a cached layer and propagates any pending pipelines its interim
    // pixels still wait on into this frame. Drops an interim hit whose demanded
    // job was evicted while off screen so this frame re-queues it.
    pub(crate) fn cached_layer(&mut self, key: &LayerRasterCacheKey) -> Option<Retained> {
        let retained = self.layer_cache.get(key)?;
        if retained.pixels.is_interim() {
            if retained.pixels.has_dropped_demand() {
                return None;
            }
            self.pipelines.note_interim_read(
                &self.frame_stats,
                retained.pixels.deps(),
                retained.area(),
            );
        }
        Some(retained)
    }

    // Drops only the kept layers and blurred shadows whose awaited pipelines
    // have landed.
    fn drop_kept_drawing(&mut self, deferred: DeferredFills) {
        self.layer_cache.drop_landed(deferred);
        self.shadow_surfaces.drop_landed(deferred);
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
        self.effect_renderer.warm_after_first_frame();
        if let Some(records) = self.pipelines.recent_after_update.take() {
            self.warm_recent(&records);
        }
        self.pipelines.compiling()
    }

    pub(crate) fn needs_frame_warmup(&self) -> bool {
        self.history.warming_up()
            || self.pipelines.placeholder_awaits_frame()
            || self.layer_cache.disk.awaits_frame()
            || self.warmup_due_in() == Some(Duration::ZERO)
    }

    // How long until a fill the fresh fill limit held back may be drawn.
    pub(crate) fn warmup_due_in(&self) -> Option<Duration> {
        let due = self.layer_cache.fills.due()?;
        Some(due.saturating_duration_since(Instant::now()))
    }

    pub(super) fn encode_output_step<C: crate::frame_graph::FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        output: super::OutputStep<'_>,
    ) {
        let holding = self.pipelines.is_holding_frame();
        match output {
            super::OutputStep::None => {}
            super::OutputStep::Convert {
                view: output_view,
                bind_group,
                mode,
            } if !holding || matches!(mode, super::OutputMode::Screenshot) => {
                let converter = match mode {
                    super::OutputMode::Display => &self.output_converter,
                    super::OutputMode::Screenshot => &self.screenshot_converter,
                };
                if let Some(pending) = converter.encode(
                    crate::output_conversion::OutputEncodeContext {
                        device: &self.device,
                        compiler: &self.pipelines.compiler,
                        backend: self.pipelines.adapter_backend,
                        recorder: &self.pipelines.recorder,
                    },
                    recorder,
                    output_view,
                    bind_group,
                ) {
                    self.pipelines.note_required_missing(
                        &self.frame_stats,
                        PendingPipeline::from_pending(
                            pending,
                            crate::pending_pipelines::PendingKind::Other,
                        ),
                    );
                } else {
                    recorder.record_pass();
                }
            }
            super::OutputStep::Copy { from, to } if !holding => {
                recorder.copy_texture_region(crate::frame_graph::TextureRegionCopy {
                    source: from,
                    source_origin: [0, 0],
                    dest: to,
                    dest_origin: [0, 0],
                    size: [to.width, to.height],
                });
                recorder.record_pass();
            }
            super::OutputStep::Convert { .. } | super::OutputStep::Copy { .. } => {}
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn execute_frame_graph_web(
        &mut self,
        submit: &mut super::FrameSubmit,
        draw: super::FrameDraw<'_>,
        page: &std::rc::Rc<crate::offscreen::OffscreenTarget>,
        output: super::OutputStep<'_>,
        graph_start: Instant,
    ) -> (Result<(), String>, bool) {
        use crate::pipeline_compiler::FrameHold;
        let (result, execution) = {
            let mut frame_encoder = submit.begin(Some("Renderer Frame Encoder"));
            let initial_pass_count = frame_encoder.recorded_pass_count();
            let result =
                self.encode_frame(&mut frame_encoder, draw, std::rc::Rc::clone(page), output);
            if self.effect_renderer.take_skipped_draw() {
                if self.pipelines.holds_missing_fixed() {
                    self.effect_renderer
                        .note_skipped_required(&self.pipelines.stand_ins);
                }
                self.pipelines.note_skipped_composite(&self.frame_stats);
            }
            let holding = self.pipelines.is_holding_frame();
            let hold = if holding {
                FrameHold::Holding
            } else {
                FrameHold::Clear
            };
            self.pipelines.compiler.set_frame_hold(hold, &self.device);
            let execution = if result.is_ok()
                && !holding
                && frame_encoder.recorded_pass_count() > initial_pass_count
            {
                Some(frame_encoder.finish())
            } else {
                None
            };
            (result, execution)
        };
        let after_execute = Instant::now();
        if let Some(total_ms) = super::should_log_wgpu_render_stage(graph_start, after_execute) {
            log::warn!("[wgpu-render-stage:graph] total_ms={total_ms:.2}",);
        }
        if let Some(execution) = &execution {
            self.frame_stats.record_command_stats(execution.stats);
            self.pipelines.compiler.watch_paced_landing(&self.queue);
        } else {
            self.pipelines
                .compiler
                .watch_paced_landing_unsubmitted(&self.device, &self.queue);
        }
        (result, execution.is_some())
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FixedWarmUp {
    FirstScreen,
    FirstScreenCached,
    AllRecorded,
}

#[cfg(not(target_arch = "wasm32"))]
impl FixedWarmUp {
    pub(super) fn for_first_screen(
        first_screen: crate::pipeline_disk_cache::FirstScreenPipelines,
    ) -> Self {
        match first_screen {
            crate::pipeline_disk_cache::FirstScreenPipelines::Cached => Self::FirstScreenCached,
            _ => Self::FirstScreen,
        }
    }
}

pub(super) fn configure_glass_material_folds() {
    if cranpose_core::DIAGNOSTICS.glass_material_folds.equals("1") {
        cranpose_ui_graphics::set_glass_material_folds(true);
    } else if cranpose_core::DIAGNOSTICS.glass_material_folds.equals("0") {
        cranpose_ui_graphics::set_glass_material_folds(false);
    }
    log::info!(
        "[gpu-init] liquid glass material folds {}",
        if cranpose_ui_graphics::glass_material_folds_enabled() {
            "on: a pipeline per material's feature set"
        } else {
            "off: one pipeline per blend mode"
        }
    );
}
