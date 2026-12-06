use std::rc::Rc;

use web_time::Instant;

#[cfg(target_arch = "wasm32")]
use super::frame_submit::{AsyncErrorScopes, WasmSubmitOutcome};
use super::{
    FrameSubmit, GpuRenderer, ImageTextures, LayerScene, OutputMode, OutputStep, RendererPipelines,
    ViewportUniforms, damage_plan::FrameDamagePlan, should_log_wgpu_render_stage,
    text_resources::TextResources,
};
#[cfg(not(target_arch = "wasm32"))]
use super::{frame_submit::FrameSubmitError, instant_ms};
#[cfg(not(target_arch = "wasm32"))]
use crate::frame_graph::WgpuFrameGraph;
use crate::{
    frame::{FrameExecutor, Repaint, StandInMark},
    frame_graph::{FrameCommandRecorder, TextureRegionCopy, WgpuFrameGraphExecutor},
    frame_packet::{
        CancelReason, FramePacket, FrameSceneStorage, PresentOutcome, RenderReturns, SceneMotion,
    },
    glyph_run_arena::GlyphRunArena,
    gpu_stats::FrameStats,
    offscreen::OffscreenTarget,
    retained_pass::FrameScope,
};

// What a frame draws into its page: root and overlay scenes, whole or partial.
#[derive(Clone, Copy)]
struct FrameDraw<'a> {
    root: &'a LayerScene,
    overlay: Option<&'a LayerScene>,
    root_scale: f32,
    clear: wgpu::Color,
    repaint: &'a Repaint,
    scene_motion: SceneMotion,
}

// Outcome of encoding and attempting to submit one frame graph.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameGraphSubmit {
    Submitted,
    #[cfg(target_arch = "wasm32")]
    Pending,
    Empty,
    RetainedMiss,
}

impl FrameGraphSubmit {
    #[inline]
    fn kept_submit_flag(self) -> Option<bool> {
        match self {
            Self::Submitted => Some(true),
            Self::Empty => Some(false),
            #[cfg(target_arch = "wasm32")]
            Self::Pending => None,
            Self::RetainedMiss => None,
        }
    }
}

// Why frame encoding exited before output conversion and submission.
enum FrameEncodeError {
    RetainedMiss,
    Failed(String),
}

// What a frame's draws upload through: the pipelines whose layouts and
// samplers new bindings use, the viewport uniforms a draw claims a slot in,
// and the queue and stats a texture's upload goes through.
pub(crate) struct FrameUploads<'a> {
    pub(super) pipelines: &'a RendererPipelines,
    pub(super) uniforms: &'a mut ViewportUniforms,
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
    // Records and submits the frame; stages all cache writes in `frame_txn` and
    // commits them only after GPU submission is verified good (or defers them
    // until async browser validation resolves).
    pub(super) fn render_graph(
        &mut self,
        submit: &mut FrameSubmit,
        root_target: &Rc<OffscreenTarget>,
        packet: FramePacket,
        repaint: &Repaint,
        returns: &mut RenderReturns,
        output: OutputStep<'_>,
    ) -> Result<FrameGraphSubmit, String> {
        let scene_motion =
            packet.scene_motion(self.drawn_scene_update.replace(packet.scene_update));
        let clear = packet.clear_color();
        let FramePacket {
            root,
            overlay,
            root_scale,
            culled,
            ..
        } = packet;
        returns.recycled_culled = culled.and_then(crate::frame::SharedRects::into_arc);
        let page = Rc::clone(root_target);
        let draw = FrameDraw {
            root: &root,
            overlay: overlay.as_deref(),
            root_scale,
            clear,
            repaint,
            scene_motion,
        };
        self.frame_txn.begin();

        #[cfg(not(target_arch = "wasm32"))]
        let outcome = self.execute_frame_graph(submit, draw, &page, output);

        #[cfg(target_arch = "wasm32")]
        let outcome = self.execute_wasm_frame(submit, draw, &page, output);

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
        returns.scene = Some(FrameSceneStorage { root, overlay });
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
            Ok(submitted) => {
                self.flush_deferred_offscreen_releases(&mut submit.executor);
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
    fn execute_wasm_frame(
        &mut self,
        submit: &mut FrameSubmit,
        draw: FrameDraw<'_>,
        page: &Rc<OffscreenTarget>,
        output: OutputStep<'_>,
    ) -> Result<FrameGraphSubmit, String> {
        let graph_start = Instant::now();
        let errors_before = submit.error_mark();
        let async_validation = submit.validates_asynchronously();
        let (encode_outcome, submitted) = {
            let mut frame_encoder = submit.begin(Some("Renderer Frame Encoder"));
            let initial_pass_count = frame_encoder.recorded_pass_count();
            let encode_outcome =
                self.encode_frame(&mut frame_encoder, draw, Rc::clone(page), output);
            let submitted = if encode_outcome.is_ok()
                && frame_encoder.recorded_pass_count() > initial_pass_count
            {
                let scopes = (async_validation && !self.frame_txn.is_empty())
                    .then(|| AsyncErrorScopes::push(&self.device));
                let execution = frame_encoder.finish();
                let popped = scopes.map(AsyncErrorScopes::pop);
                Some((execution, popped))
            } else {
                None
            };
            (encode_outcome, submitted)
        };
        let verified = match (encode_outcome, submitted) {
            (Err(FrameEncodeError::Failed(msg)), _) => Err(msg),
            (Err(FrameEncodeError::RetainedMiss), _) => Ok(None),
            (Ok(()), None) => Ok(None),
            (Ok(()), Some((execution, popped))) => submit
                .verify_wasm_submit(execution, popped, errors_before)
                .map(Some)
                .map_err(|error| error.to_string()),
        };
        let after_execute = Instant::now();
        if let Some(total_ms) = should_log_wgpu_render_stage(graph_start, after_execute) {
            log::warn!("[wgpu-render-stage:graph] total_ms={total_ms:.2}",);
        }
        match verified {
            Err(msg) => {
                self.pipelines
                    .compiler
                    .watch_paced_landing_unsubmitted(&self.device, &self.queue);
                Err(msg)
            }
            Ok(Some(WasmSubmitOutcome::Confirmed(execution))) => {
                self.frame_stats.record_command_stats(execution.stats);
                self.pipelines.compiler.watch_paced_landing(&self.queue);
                Ok(FrameGraphSubmit::Submitted)
            }
            Ok(Some(WasmSubmitOutcome::Pending(execution, check))) => {
                self.frame_stats.record_command_stats(execution.stats);
                self.pipelines.compiler.watch_paced_landing(&self.queue);
                self.defer_frame_txn(check);
                Ok(FrameGraphSubmit::Pending)
            }
            Ok(None) => {
                self.pipelines
                    .compiler
                    .watch_paced_landing_unsubmitted(&self.device, &self.queue);
                if self.retained_miss {
                    Ok(FrameGraphSubmit::RetainedMiss)
                } else {
                    Ok(FrameGraphSubmit::Empty)
                }
            }
        }
    }

    // Records and submits the frame through the frame graph.
    #[cfg(not(target_arch = "wasm32"))]
    fn execute_frame_graph(
        &mut self,
        submit: &mut FrameSubmit,
        draw: FrameDraw<'_>,
        page: &Rc<OffscreenTarget>,
        output: OutputStep<'_>,
    ) -> Result<FrameGraphSubmit, String> {
        let graph_start = Instant::now();
        let mut encode_outcome = Ok(());
        let mut frame_graph = WgpuFrameGraph::new(Some("Renderer Frame Graph"));
        let surface = frame_graph.import_surface("renderer-surface");
        frame_graph.add_fallible_recorded_command_pass(
            Some("Renderer Frame Pass"),
            &[],
            &[surface],
            |frame_encoder| {
                encode_outcome = self.encode_frame(frame_encoder, draw, Rc::clone(page), output);
                match &encode_outcome {
                    Ok(()) => Ok(()),
                    Err(FrameEncodeError::RetainedMiss) => Err(String::new()),
                    Err(FrameEncodeError::Failed(msg)) => Err(msg.clone()),
                }
            },
        );
        let after_build = Instant::now();
        let execution = submit.execute(frame_graph);
        let after_execute = Instant::now();
        self.recall_frame_uploads();
        if let Some(total_ms) = should_log_wgpu_render_stage(graph_start, after_execute) {
            log::warn!(
                "[wgpu-render-stage:graph] total_ms={total_ms:.2} build_ms={:.2} execute_ms={:.2}",
                instant_ms(graph_start, after_build),
                instant_ms(after_build, after_execute),
            );
        }
        match (encode_outcome, execution) {
            (Err(FrameEncodeError::Failed(msg)), _) => Err(msg),
            (Err(FrameEncodeError::RetainedMiss), _) => Ok(FrameGraphSubmit::RetainedMiss),
            (Ok(()), Ok(execution)) => {
                if execution.stats.pass_count > 0 {
                    self.frame_stats.record_command_stats(execution.stats);
                }
                Ok(FrameGraphSubmit::Submitted)
            }
            (
                Ok(()),
                Err(FrameSubmitError::Graph(crate::frame_graph::FrameGraphError::NoDeclaredPasses)),
            ) => Ok(FrameGraphSubmit::Empty),
            (Ok(()), Err(error)) => Err(error.to_string()),
        }
    }

    // Records the frame: the root and overlay layer scenes into the frame's
    // target, the output conversion when the target is not the presented
    // image, and the viewport uniforms the recorded passes claimed.
    fn encode_frame<C: FrameCommandRecorder>(
        &mut self,
        recorder: &mut C,
        draw: FrameDraw<'_>,
        page: Rc<OffscreenTarget>,
        output: OutputStep<'_>,
    ) -> Result<(), FrameEncodeError> {
        let scene_motion = draw.scene_motion;
        FrameExecutor::new(self, recorder)
            .render_frame(
                draw.root,
                draw.overlay,
                page,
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
                match mode {
                    OutputMode::Display => &self.output_converter,
                    OutputMode::Screenshot => &self.screenshot_converter,
                }
                .encode(
                    &self.device,
                    recorder,
                    output_view,
                    bind_group,
                    self.pipelines.adapter_backend,
                    &self.pipelines.recorder,
                );
                recorder.record_pass();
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
        self.pipelines.end_frame(scene_motion);
        self.viewport_uniforms.uploads.finish_frame();
        self.run_store.finish_frame();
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
        for target in self.deferred_offscreen_releases.drain(..) {
            self.effect_renderer.release_offscreen(target);
        }
        self.effect_renderer.end_frame();
        executor.end_transient_frame();
        self.depth_targets.end_frame();
        self.sampled_targets.end_frame();
        self.scene_pass.end_frame();
        self.surface_atlases.end_frame();
    }
}
