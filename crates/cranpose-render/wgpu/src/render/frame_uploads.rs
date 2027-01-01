use std::rc::Rc;

#[cfg(target_arch = "wasm32")]
use super::frame_submit::SubmitScopeGuard;
use super::{
    FrameOutput, FrameSubmit, GpuRenderer, ImageTextures, OutputMode, RendererPipelines,
    damage_plan::FrameDamagePlan, frame_root::OutputStep, text_resources::TextResources,
    timed_stage_ms, timed_stage_start,
};
use crate::{
    frame::{FrameExecutor, Repaint, StandInMark},
    frame_graph::{FrameCommandRecorder, TextureRegionCopy, WgpuFrameGraphExecutor},
    frame_packet::{CancelReason, FramePacket, PresentOutcome, RenderReturns, SceneMotion},
    glyph_run_arena::GlyphRunArena,
    gpu_stats::FrameStats,
    offscreen::OffscreenTarget,
    output_conversion::encode_conversion,
    pending_pipelines::{PendingKind, PendingPipeline},
    retained_pass::FrameScope,
    scenes::SceneView,
};

// What a frame draws into its page: root and overlay scenes, whole or partial.
#[derive(Clone, Copy)]
struct FrameDraw<'a> {
    root: SceneView<'a>,
    overlay: Option<SceneView<'a>>,
    root_scale: f32,
    clear: wgpu::Color,
    repaint: &'a Repaint,
    scene_motion: SceneMotion,
}

// Target and pre-frame device-error state passed into `render_graph`.
pub(super) struct GraphTarget<'a> {
    pub(super) root: &'a Rc<OffscreenTarget>,
    pub(super) output: OutputStep<'a>,
    pub(super) error_state: u64,
}

// Outcome of encoding and attempting to submit one frame graph.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameGraphSubmit {
    Submitted,
    #[cfg(target_arch = "wasm32")]
    Pending,
    #[cfg(target_arch = "wasm32")]
    Deferred,
    Empty,
    RetainedMiss,
}

impl FrameGraphSubmit {
    #[inline]
    fn kept_submit_flag(self) -> Option<bool> {
        match self {
            // A pending browser frame submitted under validation error scopes;
            // keep its damage state so the next frame retains partial-repaint
            // reuse. If async validation later fails, settlement invalidates
            // kept damage and schedules a full recovery redraw.
            Self::Submitted => Some(true),
            #[cfg(target_arch = "wasm32")]
            Self::Pending => Some(true),
            Self::Empty => Some(false),
            #[cfg(target_arch = "wasm32")]
            Self::Deferred => None,
            Self::RetainedMiss => None,
        }
    }
}

// Why frame encoding exited before output conversion and submission.
enum FrameEncodeError {
    RetainedMiss,
    Failed(String),
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum WasmValidation {
    Sync,
    Async,
}

#[cfg(target_arch = "wasm32")]
enum WasmFinish {
    None,
    Sync(crate::frame_graph::FrameGraphExecution),
    Watched(crate::frame_graph::FrameGraphExecution, usize),
    Deferred,
    ValidationFailed,
}

// What a frame's draws upload through: the pipelines whose layouts and
// samplers new bindings use, and the queue and stats a texture's upload goes
// through.
pub(crate) struct FrameUploads<'a> {
    pub(super) pipelines: &'a RendererPipelines,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) stats: &'a mut FrameStats,
}

// The renderer's parts a draw of text or an image borrows apart: the text
// caches, the image textures and what their uploads go through.
pub(crate) struct DrawParts<'a> {
    pub(crate) text: &'a mut TextResources,
    pub(crate) images: &'a mut ImageTextures,
    pub(crate) upload: FrameUploads<'a>,
}

#[expect(clippy::multiple_inherent_impl, reason = "frame uploads in their file")]
impl GpuRenderer {
    // Whether the GPU still reads the upload buffers of so many frames that
    // the next frame is deferred, or the device has already been lost: a caller
    // asks before it builds the frame so a destroyed device never loops on
    // `UploadsBehind`.
    pub(crate) fn check_uploads_behind(
        &self,
        submit: &mut FrameSubmit,
    ) -> Result<(), CancelReason> {
        if self.device_errors.lost() {
            return Err(CancelReason::DeviceLost);
        }
        if !submit.executor.upload_allocators.behind_gpu(&self.device) {
            return Ok(());
        }
        Err(self.resolve_uploads_behind())
    }

    #[cold]
    #[inline(never)]
    fn resolve_uploads_behind(&self) -> CancelReason {
        // `behind_gpu` polled the device once; a lost or destroyed device
        // leaves pending maps behind and must report `DeviceLost` so host
        // recovery runs.
        if self.device_errors.lost() {
            return CancelReason::DeviceLost;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !self.device.is_valid() {
            self.device_errors.mark_lost();
            return CancelReason::DeviceLost;
        }
        CancelReason::UploadsBehind
    }

    #[inline]
    pub(super) fn preflight(
        &mut self,
        submit: &mut FrameSubmit,
        packet: &FramePacket,
        (viewport, output): ((u32, u32), FrameOutput<'_>),
        surface_epoch: u64,
    ) -> Result<u64, CancelReason> {
        if packet.renderer_epoch != self.renderer_epoch {
            return Err(CancelReason::RendererEpoch);
        }
        if packet.surface_epoch != surface_epoch {
            return Err(CancelReason::SurfaceEpoch);
        }
        if packet.viewport != viewport {
            return Err(CancelReason::Viewport);
        }
        #[cfg(target_arch = "wasm32")]
        if submit.validates_asynchronously() && self.frame_txn.is_pending_full() {
            self.frame_txn.note_deferred_for_slot();
            return Err(CancelReason::SubmitQueueFull);
        }
        let device_state = self.device_errors.begin_frame().map_err(|failure| {
            #[cfg(not(target_arch = "wasm32"))]
            let failure = self.resolve_submit_failure(failure);
            match failure {
                crate::device_error_sentry::SubmitDeviceFailure::Lost => CancelReason::DeviceLost,
                crate::device_error_sentry::SubmitDeviceFailure::Error => CancelReason::DeviceError,
            }
        })?;
        match self.check_uploads_behind(submit) {
            Ok(()) => {}
            Err(CancelReason::UploadsBehind) if matches!(output.mode, OutputMode::Screenshot) => {
                // A screenshot is taken outside the frame loop: it waits for the
                // GPU. Every other frame is deferred, and its caller learns so.
                drop(self.device.poll(wgpu::PollType::wait_indefinitely()));
                if self.device_errors.lost() {
                    return Err(CancelReason::DeviceLost);
                }
            }
            Err(reason) => return Err(reason),
        }
        let uploads = &submit.executor.upload_allocators;
        self.frame_stats.upload_buffers.set(uploads.buffer_count());
        Ok(device_state)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[cold]
    #[inline(never)]
    fn resolve_submit_failure(
        &self,
        failure: crate::device_error_sentry::SubmitDeviceFailure,
    ) -> crate::device_error_sentry::SubmitDeviceFailure {
        if failure == crate::device_error_sentry::SubmitDeviceFailure::Error {
            // `Device::destroy` suppresses uncaptured errors and withholds its
            // loss callback until a poll sees an empty queue; polling without
            // blocking and checking validity wakes host recovery with no frame
            // wait and zero cost on healthy frames.
            crate::apple_pool::drain_after(|| drop(self.device.poll(wgpu::PollType::Poll)));
            if self.device_errors.lost() {
                return crate::device_error_sentry::SubmitDeviceFailure::Lost;
            }
            if !self.device.is_valid() {
                self.device_errors.mark_lost();
                return crate::device_error_sentry::SubmitDeviceFailure::Lost;
            }
        }
        failure
    }

    // Records and submits the frame; stages all cache writes in `frame_txn` and
    // commits them only after GPU submission is verified good (or defers them
    // until async browser validation resolves).
    pub(super) fn render_graph(
        &mut self,
        submit: &mut FrameSubmit,
        target: &GraphTarget<'_>,
        packet: FramePacket,
        repaint: &Repaint,
        returns: &mut RenderReturns,
    ) -> Result<FrameGraphSubmit, String> {
        let scene_motion =
            packet.scene_motion(self.drawn_scene_update.replace(packet.scene_update));
        self.layer_cache.paintings.same_scene = scene_motion == SceneMotion::Still;
        let clear = packet.clear_color();
        let FramePacket {
            scenes,
            root,
            overlay,
            root_scale,
            culled,
            ..
        } = packet;
        returns.recycled_culled = culled.and_then(crate::frame::SharedRects::into_arc);
        let page = Rc::clone(target.root);
        let draw = FrameDraw {
            root: scenes.view(root),
            overlay: overlay.map(|overlay| scenes.view(overlay)),
            root_scale,
            clear,
            repaint,
            scene_motion,
        };
        self.frame_txn.begin();

        #[cfg(not(target_arch = "wasm32"))]
        let outcome = self.execute_frame_graph(submit, draw, &page, target);

        #[cfg(target_arch = "wasm32")]
        let outcome = self.execute_wasm_frame(submit, draw, &page, target);

        match outcome {
            Ok(FrameGraphSubmit::Submitted) => {
                self.commit_frame_txn();
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.pipelines.recorder.note_frame_drawn();
                    self.effect_renderer.warm_after_first_frame();
                    if let Some(records) = self.pipelines.recent_after_update.take() {
                        self.warm_recent(&records);
                    }
                }
            }
            #[cfg(target_arch = "wasm32")]
            Ok(FrameGraphSubmit::Pending) => {}
            _ => {
                let invalidate_retained = std::mem::take(&mut self.retained_miss)
                    || matches!(outcome, Ok(FrameGraphSubmit::RetainedMiss));
                self.rollback_frame_txn(&mut submit.executor);
                self.drop_unsubmitted_frame(invalidate_retained);
            }
        }
        returns.scene = Some(scenes);
        outcome
    }

    pub(super) fn finish_render_outcome(
        &mut self,
        outcome: Result<FrameGraphSubmit, String>,
        plan: Option<FrameDamagePlan>,
        scope: FrameScope,
        stand_ins_at_start: StandInMark,
        submit: &mut FrameSubmit,
        returns: &mut RenderReturns,
    ) -> Result<(), String> {
        match outcome {
            Ok(FrameGraphSubmit::RetainedMiss) => {
                if let Some(plan) = plan {
                    plan.recycle(&mut self.damage.pool);
                }
                self.flush_unsubmitted_releases(&mut submit.executor);
                returns.target = None;
                returns.held = None;
                returns.outcome = PresentOutcome::Cancelled(CancelReason::NeedsWhole);
                returns.retained_recompile = true;
                returns.retained_catalog = self.retained_chunks.take_catalog_update();
                Ok(())
            }
            #[cfg(target_arch = "wasm32")]
            Ok(FrameGraphSubmit::Deferred) => {
                if let Some(plan) = plan {
                    plan.recycle(&mut self.damage.pool);
                }
                self.flush_unsubmitted_releases(&mut submit.executor);
                self.record_pool_sizes(&submit.executor);
                self.effect_renderer
                    .merge_and_reset_debug_counters(&self.frame_stats);
                returns.target = None;
                returns.held = None;
                returns.outcome = PresentOutcome::Cancelled(CancelReason::SubmitQueueFull);
                returns.retained_catalog = self.retained_chunks.take_catalog_update();
                Ok(())
            }
            Ok(submitted) => {
                #[cfg(target_arch = "wasm32")]
                {
                    self.frame_txn.clear_retry_needed();
                    self.frame_txn.clear_deferred_for_slot();
                }
                if submitted == FrameGraphSubmit::Empty {
                    self.trim_idle_uploads(submit);
                }
                if plan.as_ref().is_some_and(|p| p.repaint == Repaint::Nothing) {
                    self.layer_cache.note_unchanged_disk_shown();
                }
                self.flush_deferred_offscreen_releases(plan.as_ref(), &mut submit.executor);
                self.record_pool_sizes(&submit.executor);
                self.effect_renderer
                    .merge_and_reset_debug_counters(&self.frame_stats);
                returns.held =
                    self.keep_window(plan, submitted.kept_submit_flag(), stand_ins_at_start);
                self.end_retained_frame(scope, returns);
                returns.outcome = PresentOutcome::Presented;
                Ok(())
            }
            Err(error) => {
                self.flush_unsubmitted_releases(&mut submit.executor);
                self.record_pool_sizes(&submit.executor);
                self.effect_renderer
                    .merge_and_reset_debug_counters(&self.frame_stats);
                returns.held = self.keep_window(plan, None, stand_ins_at_start);
                returns.retained_catalog = self.retained_chunks.take_catalog_update();
                Err(error)
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn finish_wasm_encoder(
        &mut self,
        frame_encoder: crate::frame_graph::WgpuFrameEncoder<'_>,
        validation: WasmValidation,
    ) -> WasmFinish {
        if validation == WasmValidation::Sync || self.frame_txn.is_empty() {
            return WasmFinish::Sync(frame_encoder.finish());
        }
        let Some(slot_id) = self
            .frame_txn
            .acquire_pending_slot(&self.device, &self.device_errors)
        else {
            // Pending validation queue is full: never submit unvalidated.
            drop(frame_encoder);
            self.frame_txn.note_deferred_for_slot();
            return WasmFinish::Deferred;
        };
        let Some(pool) = self.frame_txn.validation_pool() else {
            drop(frame_encoder);
            self.frame_txn.release_unused_slot(slot_id);
            self.frame_txn.note_deferred_for_slot();
            return WasmFinish::Deferred;
        };
        let guard = SubmitScopeGuard::push(pool);
        let execution = frame_encoder.finish();
        if guard.pop_into(slot_id) {
            WasmFinish::Watched(execution, slot_id)
        } else {
            self.frame_txn.release_unused_slot(slot_id);
            WasmFinish::ValidationFailed
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn execute_wasm_frame(
        &mut self,
        submit: &mut FrameSubmit,
        draw: FrameDraw<'_>,
        page: &Rc<OffscreenTarget>,
        target: &GraphTarget<'_>,
    ) -> Result<FrameGraphSubmit, String> {
        let graph_start = timed_stage_start();
        let validation = if submit.validates_asynchronously() {
            WasmValidation::Async
        } else {
            WasmValidation::Sync
        };
        let uncaptured_before = if validation == WasmValidation::Async {
            self.device_errors.uncaptured_error_count()
        } else {
            0
        };
        let (encode_outcome, finish) = {
            let (mut frame_encoder, scratch) = submit.begin(Some("Renderer Frame Encoder"));
            let initial_pass_count = frame_encoder.recorded_pass_count();
            let encode_outcome = self.encode_frame(
                (&mut frame_encoder, scratch),
                draw,
                Rc::clone(page),
                target.output,
            );
            let finish = if encode_outcome.is_ok()
                && frame_encoder.recorded_pass_count() > initial_pass_count
            {
                self.finish_wasm_encoder(frame_encoder, validation)
            } else {
                drop(frame_encoder);
                WasmFinish::None
            };
            (encode_outcome, finish)
        };
        self.recall_frame_uploads();
        if let Some(total_ms) = timed_stage_ms(graph_start) {
            log::warn!("[wgpu-render-stage:graph] total_ms={total_ms:.2}");
        }
        let (execution, watched_slot, kind) = match (encode_outcome, finish) {
            (Err(FrameEncodeError::Failed(msg)), _) => {
                self.pipelines
                    .compiler
                    .watch_paced_landing_unsubmitted(&self.device, &self.queue);
                return Err(msg);
            }
            (Ok(()), WasmFinish::Deferred) => {
                self.pipelines
                    .compiler
                    .watch_paced_landing_unsubmitted(&self.device, &self.queue);
                return Ok(FrameGraphSubmit::Deferred);
            }
            (Ok(()), WasmFinish::ValidationFailed) => {
                self.pipelines
                    .compiler
                    .watch_paced_landing_unsubmitted(&self.device, &self.queue);
                return Err("webgpu submit validation scope binding failed".to_string());
            }
            (Err(FrameEncodeError::RetainedMiss), _) | (Ok(()), WasmFinish::None) => {
                self.pipelines
                    .compiler
                    .watch_paced_landing_unsubmitted(&self.device, &self.queue);
                return Ok(if self.retained_miss {
                    FrameGraphSubmit::RetainedMiss
                } else {
                    FrameGraphSubmit::Empty
                });
            }
            (Ok(()), WasmFinish::Sync(execution)) => (execution, None, FrameGraphSubmit::Submitted),
            (Ok(()), WasmFinish::Watched(execution, slot_id)) => {
                (execution, Some(slot_id), FrameGraphSubmit::Pending)
            }
        };
        if let Err(failure) = self.device_errors.verify_since(target.error_state) {
            if let Some(slot_id) = watched_slot {
                self.frame_txn.abandon_in_flight_slot(slot_id);
            }
            self.pipelines
                .compiler
                .watch_paced_landing_unsubmitted(&self.device, &self.queue);
            return Err(failure.message().to_owned());
        }
        self.frame_stats.record_command_stats(execution.stats);
        self.pipelines.compiler.watch_paced_landing(&self.queue);
        if let Some(slot_id) = watched_slot {
            self.defer_frame_txn_into(slot_id, uncaptured_before);
        }
        Ok(kind)
    }

    // Records and submits the frame directly without allocating a one-pass graph.
    #[cfg(not(target_arch = "wasm32"))]
    fn execute_frame_graph(
        &mut self,
        submit: &mut FrameSubmit,
        draw: FrameDraw<'_>,
        page: &Rc<OffscreenTarget>,
        target: &GraphTarget<'_>,
    ) -> Result<FrameGraphSubmit, String> {
        let graph_start = timed_stage_start();
        let mut encode_outcome = Ok(());
        let execution = submit.execute_single_recorded_pass(
            Some("Renderer Frame Graph"),
            |frame_encoder, scratch| {
                encode_outcome = self.encode_frame(
                    (frame_encoder, scratch),
                    draw,
                    Rc::clone(page),
                    target.output,
                );
                match &encode_outcome {
                    Ok(()) => Ok(()),
                    Err(FrameEncodeError::RetainedMiss) => Err(String::new()),
                    Err(FrameEncodeError::Failed(msg)) => Err(msg.clone()),
                }
            },
        );
        self.recall_frame_uploads();
        if let Some(total_ms) = timed_stage_ms(graph_start) {
            log::warn!("[wgpu-render-stage:graph] total_ms={total_ms:.2}");
        }
        match (encode_outcome, execution) {
            (Err(FrameEncodeError::Failed(msg)), _) => Err(msg),
            (Err(FrameEncodeError::RetainedMiss), _) => Ok(FrameGraphSubmit::RetainedMiss),
            (Ok(()), Ok(execution)) => {
                if let Err(failure) = self.device_errors.verify_since(target.error_state) {
                    return Err(self.resolve_submit_failure(failure).message().to_owned());
                }
                if execution.submission.is_none() || execution.stats.refused_writes > 0 {
                    return Err(self
                        .resolve_submit_failure(
                            crate::device_error_sentry::SubmitDeviceFailure::Error,
                        )
                        .message()
                        .to_owned());
                }
                if execution.stats.pass_count > 0 {
                    self.frame_stats.record_command_stats(execution.stats);
                }
                Ok(FrameGraphSubmit::Submitted)
            }
            (Ok(()), Err(crate::frame_graph::FrameGraphError::NoDeclaredPasses)) => {
                Ok(FrameGraphSubmit::Empty)
            }
            (Ok(()), Err(error)) => Err(error.to_string()),
        }
    }

    // Records the frame: the root and overlay layer scenes into the frame's
    // target, the output conversion when the target is not the presented
    // image, and the viewport uniforms the recorded passes claimed.
    fn encode_frame<C: FrameCommandRecorder>(
        &mut self,
        (recorder, scratch): (&mut C, &mut crate::draw_pass::EncodeScratch),
        draw: FrameDraw<'_>,
        page: Rc<OffscreenTarget>,
        output: OutputStep<'_>,
    ) -> Result<(), FrameEncodeError> {
        let scene_motion = draw.scene_motion;
        FrameExecutor::new(self, &mut scratch.pass, recorder)
            .render_frame(
                draw.root,
                draw.overlay,
                (page, &mut scratch.blur_batch),
                draw.root_scale,
                wgpu::LoadOp::Clear(draw.clear),
                draw.repaint,
            )
            .map_err(FrameEncodeError::Failed)?;
        if self.retained_miss {
            return Err(FrameEncodeError::RetainedMiss);
        }
        self.finish_encoded_frame(recorder, output, scene_motion)
            .map_err(FrameEncodeError::Failed)
    }

    // Finishes encoding a frame after its layers rendered: output conversion,
    // pending upload staging, and per-frame bookkeeping.
    fn finish_encoded_frame<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        output: OutputStep<'_>,
        scene_motion: SceneMotion,
    ) -> Result<(), String> {
        match output {
            OutputStep::None => {}
            OutputStep::Convert {
                view: output_view,
                bind_group,
                mode,
            } => {
                let pipeline = match mode {
                    OutputMode::Display => {
                        self.output_converter.for_frame(&self.pipelines.recorder)
                    }
                    OutputMode::Screenshot => self
                        .screenshot_converter
                        .for_capture(&self.pipelines.recorder),
                };
                encode_conversion(recorder, output_view, bind_group, pipeline);
                recorder.record_pass();
            }
            OutputStep::Background { view, color } => {
                drop(recorder.begin_color_pass(
                    "Output Background Pass",
                    view,
                    wgpu::LoadOp::Clear(color),
                ));
                recorder.record_pass();
                self.pipelines.note_placeholder(
                    &self.frame_stats,
                    PendingPipeline::fixed(self.output_converter.pipeline(), PendingKind::Output),
                );
            }
            OutputStep::Copy { from, to } => {
                recorder.copy_texture_region(TextureRegionCopy {
                    source: from,
                    source_origin: [0, 0],
                    dest: to,
                    dest_origin: [0, 0],
                    size: [to.width, to.height],
                });
                // The image takes the copy even when the frame drew nothing.
                recorder.record_pass();
            }
        }
        self.stage_frame_uploads(recorder);
        self.depth_gate.end_frame();
        #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
        self.effect_renderer.shader_cache.queue_waiting();
        self.pipelines.end_frame(scene_motion);
        self.viewport_uniforms.uploads.finish_frame();
        self.run_store.finish_frame();
        self.stage_side_scratch.foreground.flat_segments.end_frame();
        Ok(())
    }

    // Drops what a frame that submitted nothing left behind: uploads no
    // command reached, and kept outputs no draw filled. Persistent caches were
    // rolled back via `FrameCacheTxn`; retained chunks invalidate only when a
    // retained miss signaled a recompile.
    pub(super) fn drop_unsubmitted_frame(&mut self, invalidate_retained: bool) {
        self.layer_cache.disk.forget_unsubmitted();
        self.run_store.invalidate_uploads();
        if invalidate_retained {
            self.retained_chunks.invalidate();
        }
        self.text.glyph_gpu_run_cache.clear();
        self.text.glyph_run_arena = GlyphRunArena::new(self.copy_free);
    }

    // Releases transient and deferred pool textures after an aborted or failed
    // frame without aging or evicting committed cache entries and gates.
    pub(super) fn flush_unsubmitted_releases(&mut self, executor: &mut WgpuFrameGraphExecutor) {
        self.layer_cache.paintings.forget_ask();
        for target in self.deferred_offscreen_releases.drain(..) {
            self.effect_renderer.release_offscreen(target);
        }
        self.end_frame_pools(executor);
    }

    fn flush_deferred_offscreen_releases(
        &mut self,
        plan: Option<&FrameDamagePlan>,
        executor: &mut WgpuFrameGraphExecutor,
    ) {
        self.gates.end_frame(&mut self.layer_cache);
        for target in self.deferred_offscreen_releases.drain(..) {
            self.effect_renderer.release_offscreen(target);
        }
        if plan.is_some_and(FrameDamagePlan::waits_undrawn) {
            self.layer_cache.end_waiting_frame();
        } else {
            self.layer_cache.end_frame();
            self.shadow_surfaces.end_frame(&self.frame_stats);
        }
        self.return_released_layer_targets(executor);
        self.end_frame_pools(executor);
    }
}
