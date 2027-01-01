use std::iter::Peekable;

use super::{
    Batch, PassPrep, PassScratch, PassTarget, RunCalls, SegmentLayout, TrackedPass,
    batch::{
        PassCmds, RetainedGlyphsBatch, RetainedShapesBatch, RetainedSource, group_glyph_batches,
        stage_scissor,
    },
    interiors_first::takes_depth,
    mixed_turns::turns_mixed,
    part_order::{in_draw_order, joined_layers, joined_shadows},
    pass_buffers::PassBuffers,
    pass_segment::PassSegments,
    retained::PendingRetained,
    tracked_pass::DrawKind,
};
use crate::{
    effect_renderer::TexelLayer,
    frame_graph::FrameCommandRecorder,
    instant_triangles::InstantBlend,
    lazy_resource::Pending,
    mesh_fallback::MeshBlend,
    pipeline_compiler::CompileLane,
    render::{GlyphKind, GpuRenderer, ImageSlot, PassDepth, PassFrame, RunStage},
    retained_pass::RetainedChunk,
    run_store::RunDrawCall,
    scene::RunDraw,
    shape_pipelines::PipelineDemand,
};

impl GpuRenderer {
    /// Uploads the quads a prepared pass drew into its scratch: image
    /// vertices, shadow instances and glyph instances, each when there are
    /// any.
    fn upload_pass_buffers<C: FrameCommandRecorder>(
        &self,
        recorder: &mut C,
        scratch: &mut PassScratch,
    ) -> PassBuffers {
        let builder = &scratch.meshes.builder;
        PassBuffers {
            meshes: (!builder.is_empty()).then(|| crate::mesh_fallback::MeshBuffers {
                vertices: recorder.upload_buffer(
                    crate::frame_graph::UploadAllocatorSpec::vertex(
                        "Mesh Fallback Vertex Buffer",
                        size_of::<crate::mesh_fallback::MeshVertex>() as u64,
                    ),
                    &self.device,
                    bytemuck::cast_slice(builder.vertices()),
                ),
                indices: recorder.upload_buffer(
                    crate::frame_graph::UploadAllocatorSpec::index(
                        "Mesh Fallback Index Buffer",
                        size_of::<u16>() as u64,
                    ),
                    &self.device,
                    bytemuck::cast_slice(builder.indices()),
                ),
            }),
            images: (!scratch.images.indices.is_empty()).then(|| {
                ImageSlot::upload(
                    recorder,
                    &self.device,
                    &scratch.images.vertices,
                    &scratch.images.indices,
                    &scratch.images.clips,
                )
            }),
            shadows: (!scratch.shadow_instances.is_empty())
                .then(|| self.upload_shadow_instances(recorder, &scratch.shadow_instances)),
            layers: (!scratch.layers.is_empty())
                .then(|| TexelLayer::upload(&scratch.layers, recorder, &self.device)),
            glyphs: self.upload_plain_glyphs(recorder, &mut scratch.glyph_instances),
            turned_glyphs: (!scratch.glyph_instances.turned.is_empty())
                .then(|| self.upload_turned_glyphs(recorder, &scratch.glyph_instances.turned)),
            instant: scratch.instant.upload(&self.device),
        }
    }

    fn upload_plain_glyphs<C: FrameCommandRecorder>(
        &self,
        recorder: &mut C,
        glyphs: &mut crate::render::GlyphInstances,
    ) -> Option<crate::frame_graph::BufferUpload> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
        let has_chunks = glyphs.has_plain_chunks();
        #[cfg(any(target_arch = "wasm32", target_os = "zkvm"))]
        let has_chunks = false;
        if !has_chunks && glyphs.plain.is_empty() {
            return None;
        }
        if crate::gpu_stats::gpu_stats_enabled() {
            let plain_pixels: f64 = glyphs
                .plain
                .iter()
                .map(crate::render::GlyphInstance::pixels)
                .sum();
            #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
            let chunk_pixels: f64 = if has_chunks {
                glyphs
                    .plain_chunks_iter()
                    .map(crate::render::GlyphInstance::pixels)
                    .sum()
            } else {
                0.0
            };
            #[cfg(any(target_arch = "wasm32", target_os = "zkvm"))]
            let chunk_pixels = 0.0;
            self.frame_stats
                .add_glyph_pixels(plain_pixels + chunk_pixels);
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
        if let Some(chunks) = glyphs.plain_chunks.as_deref_mut()
            && !chunks.is_empty()
        {
            return Some(self.upload_glyph_chunks(recorder, &glyphs.plain, chunks));
        }
        Some(self.upload_glyph_instances(recorder, &glyphs.plain))
    }

    /// Draws the segments into the target as one render pass, ops and
    /// composites interleaved in z order. Returns whether anything was drawn;
    /// when nothing draws and the load op clears, a clear pass runs instead so
    /// the target still holds its base.
    pub(crate) fn encode_pass<'s, C: FrameCommandRecorder>(
        &mut self,
        (recorder, scratch): (&mut C, &mut PassScratch),
        target: PassTarget<'_>,
        (segments, layout): (impl Into<PassSegments<'s>>, SegmentLayout),
        load_op: wgpu::LoadOp<wgpu::Color>,
        label: &'static str,
    ) -> Result<bool, String> {
        self.encode_pass_segments(
            (recorder, scratch),
            target,
            (segments.into(), layout),
            load_op,
            label,
        )
    }

    fn encode_pass_segments<C: FrameCommandRecorder>(
        &mut self,
        (recorder, scratch): (&mut C, &mut PassScratch),
        target: PassTarget<'_>,
        (segments, layout): (PassSegments<'_>, SegmentLayout),
        load_op: wgpu::LoadOp<wgpu::Color>,
        label: &'static str,
    ) -> Result<bool, String> {
        if self.retained_miss {
            return Ok(false);
        }
        scratch.clear();
        let (depth, depth_keys) = self.pass_depth(segments);
        let mut prep = PassPrep::new(
            recorder,
            (target, layout, load_op),
            (depth, depth_keys),
            turns_mixed(segments),
            scratch,
        );
        let prepared = prep.segments(self, segments, scratch);
        if scratch.retained_miss {
            self.abort_pass_retained_miss(prep, scratch);
            return Ok(false);
        }
        prep.finish(self, scratch);
        let prepared = match (prepared, prep.oversized_record) {
            (Ok(()), Some(record)) => Err(format!(
                "shape record {record} does not fit in an empty arena chunk"
            )),
            (result, _) => result,
        };
        #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
        scratch
            .glyph_instances
            .finalize_plain_chunks(&mut scratch.glyph_cmds);
        let mut parts = self.draw_parts();
        parts.text.flush_glyph_uploads(&mut parts.upload);
        // Text whose pipeline is not built stands in before the builds this
        // pass starts: one that lands as the pass encodes draws the next
        // frame.
        self.pipelines.lay_glyphs(
            depth,
            (&scratch.glyph_instances, &scratch.glyph_cmds),
            &mut scratch.instant,
        );
        self.prefetch_overlay_pipelines(
            &prep.batches,
            scratch,
            (depth, self.pipelines.frame_lane()),
            &mut |_| {},
        );
        if let Some(depth_keys) = prep.depth_keys.take() {
            self.await_depth_pipelines(&prep.batches, scratch, &depth_keys);
        }
        self.pipelines.ensure_run_pipelines(&mut prep.pipelines);
        if self.run_store.awaited_trig().is_some() {
            self.pipelines
                .queue_mesh_stand_in(PassDepth::Off, MeshBlend::Paint);
        }
        let mut batches = prep.batches;
        scratch.arena_draws = prep.arena_draws;
        scratch.meshes = prep.meshes;
        scratch.pipelines = prep.pipelines;
        scratch.held = prep.held;
        scratch.unpainted = prep.unpainted.into_room();
        let buffers = if prepared.is_ok() {
            self.upload_pass_buffers(recorder, scratch)
        } else {
            PassBuffers::default()
        };
        let result = match prepared {
            Err(error) => Err(error),
            Ok(()) if batches.is_empty() => {
                if matches!(load_op, wgpu::LoadOp::Clear(_)) {
                    self.clear_target(recorder, target.view, load_op);
                }
                Ok(false)
            }
            Ok(()) => {
                if scratch.has_composite {
                    self.effect_renderer.record_composite_pass();
                }
                group_glyph_batches(&batches, scratch);
                let draw_result = self.run_scene_pass(
                    (recorder, scratch),
                    (label, target, layout, load_op, depth),
                    (&batches, segments, &buffers),
                );
                if !scratch.pending_retained.is_empty() {
                    self.finish_pending_retained(scratch, draw_result.is_ok());
                }
                draw_result.map(|()| true)
            }
        };
        batches.clear();
        scratch.batches = batches;
        result
    }

    fn run_scene_pass<C: FrameCommandRecorder>(
        &mut self,
        (recorder, scratch): (&mut C, &PassScratch),
        (label, target, layout, load_op, depth): (
            &'static str,
            PassTarget<'_>,
            SegmentLayout,
            wgpu::LoadOp<wgpu::Color>,
            PassDepth,
        ),
        (batches, segments, buffers): (&[Batch], PassSegments<'_>, &PassBuffers),
    ) -> Result<(), String> {
        let mut load_op = load_op;
        let pre_clear = self.effect_renderer.anv_fast_clear.prepare_pass(
            &self.device,
            recorder,
            segments,
            crate::anv_fast_clear::PreClearPass::new(target, layout, depth),
            &mut load_op,
        );
        let frame = PassFrame {
            size: (target.width, target.height),
            depth,
        };
        let bounds = self.surface_atlases.viewport_bounds();
        let part_quads = self.part_quads(batches, scratch, depth);
        let mut rest = batches;
        let mut draw_result = Ok(());
        while draw_result.is_ok() && !rest.is_empty() {
            let part;
            (part, rest) = rest.split_at(self.part_len(rest, scratch, part_quads));
            {
                // The block ends the pass where it lies: `drop` would move it first.
                let mut pass = self.begin_scene_pass(recorder, label, target, load_op, depth);
                let mut tracked = TrackedPass::new(&mut pass, frame.size, bounds);
                if part.as_ptr() == batches.as_ptr() {
                    self.effect_renderer
                        .anv_fast_clear
                        .draw_pre_clear(&mut tracked, &pre_clear);
                }
                draw_result = self.draw_batches(
                    &mut tracked,
                    frame,
                    (part, segments),
                    PassCmds::from_scratch(scratch),
                    (buffers, &scratch.pending_retained),
                );
            }
            load_op = wgpu::LoadOp::Load;
            recorder.record_pass();
        }
        self.effect_renderer
            .anv_fast_clear
            .finish_pass(&self.device, &pre_clear);
        draw_result
    }

    pub(crate) fn pass_uses_depth(&self, segments: PassSegments<'_>) -> bool {
        matches!(self.pass_depth(segments).0, PassDepth::On)
    }

    // The depth a pass over `run` alone draws with.
    pub(crate) fn run_pass_depth(&self, run: &RunDraw) -> PassDepth {
        let occludes = || run.segment_records().any(|records| records.occluders);
        if self.depth_gate.is_open() && occludes() {
            PassDepth::On
        } else {
            PassDepth::Off
        }
    }

    // The depth a pass over `segments` draws with, and the shape pipelines
    // it collects for a depth buffer when it could take one but its gate is
    // still shut.
    fn pass_depth(&self, segments: PassSegments<'_>) -> (PassDepth, Option<PipelineDemand>) {
        let takes_depth = self.depth_gate.may() && takes_depth(segments);
        if takes_depth && self.depth_gate.is_open() {
            (PassDepth::On, None)
        } else {
            (PassDepth::Off, takes_depth.then(PipelineDemand::default))
        }
    }

    /// Starts on `lane` the builds of the image, glyph and shadow pipelines a
    /// prepared pass draws with, with a depth buffer or not, that are
    /// missing, handing `awaited` each still to land;
    /// [`GpuRenderer::ensure_run_pipelines`] starts its shapes' and the
    /// pass's composites start theirs as it prepares them. A launch's first
    /// frame needs about fifteen; built one after another where the pass
    /// reached each, they held the gauntlet's first frame 1.1 s on an Apple
    /// M5 with no Metal shader cached. Where the compiler's threads run, the
    /// pass leaves out a draw whose pipeline is still to land; elsewhere it
    /// builds each where it draws with it.
    fn prefetch_overlay_pipelines(
        &self,
        batches: &[Batch],
        scratch: &PassScratch,
        request: (PassDepth, CompileLane),
        awaited: &mut impl FnMut(Pending<wgpu::RenderPipeline>),
    ) {
        for batch in batches {
            match batch {
                Batch::Images {
                    cmds, blend_mode, ..
                } => self.pipelines.prefetch_image_pipelines(
                    &scratch.images.cmds[cmds.clone()],
                    *blend_mode,
                    request,
                    awaited,
                ),
                Batch::Glyphs { cmds, .. } => self.pipelines.prefetch_glyph_pipelines(
                    &scratch.glyph_cmds[cmds.clone()],
                    request,
                    awaited,
                ),
                Batch::RetainedGlyphs(index) => self.prefetch_retained_glyphs(
                    &scratch.retained_glyphs[*index as usize],
                    &scratch.pending_retained,
                    request,
                    awaited,
                ),
                Batch::Shadows { .. } => {
                    self.pipelines.prefetch_shadow_pipeline(request, awaited);
                }
                Batch::Composite(_, prepared) => self.effect_renderer.prefetch_composite_pipeline(
                    &self.device,
                    prepared,
                    request,
                    awaited,
                ),
                Batch::Projective(_, prepared) => {
                    self.effect_renderer.prefetch_projective_pipeline(
                        &self.device,
                        prepared,
                        request,
                        awaited,
                    );
                }
                Batch::StoreRun { .. }
                | Batch::Arena { .. }
                | Batch::RetainedShapes(_)
                | Batch::Shader(..)
                | Batch::Instant(..) => {}
            }
        }
    }

    // Queues on the demanded lane the pipelines a pass drawn without the
    // depth pre-pass it takes would have drawn with: its shapes' with
    // `depth_keys` and the interiors they lay down, and its images', glyphs',
    // shadows' and blits' with a depth buffer. The depth gate opens once they
    // land.
    fn await_depth_pipelines(
        &mut self,
        batches: &[Batch],
        scratch: &PassScratch,
        depth_keys: &PipelineDemand,
    ) {
        let mut awaited = self.depth_gate.take_awaited();
        self.pipelines.demand_depth(depth_keys, &mut awaited);
        self.prefetch_overlay_pipelines(
            batches,
            scratch,
            (PassDepth::On, CompileLane::Demanded),
            &mut |pending| awaited.push(pending),
        );
        self.depth_gate.waited_for(awaited);
    }

    #[cold]
    #[inline(never)]
    fn abort_pass_retained_miss<C: FrameCommandRecorder>(
        &mut self,
        mut prep: PassPrep<'_, '_, C>,
        scratch: &mut PassScratch,
    ) {
        if let Some(open) = prep.chunk {
            self.run_store.discard_open_arena(open);
        }
        self.retained_miss = true;
        scratch.arena_draws = prep.arena_draws;
        scratch.meshes = prep.meshes;
        scratch.pipelines = prep.pipelines;
        // The draws held at the miss point into the glyph commands of this
        // pass, which the next one starts empty.
        prep.held.take();
        scratch.held = prep.held;
        scratch.unpainted = prep.unpainted.into_room();
        prep.batches.clear();
        scratch.batches = prep.batches;
    }

    fn retained_draw_stand_ins(&self) -> (u32, u32, u64) {
        (
            self.frame_stats.placeholder_draws.get(),
            self.frame_stats.shape_pipeline_fallback_draws.get(),
            self.pipelines.stand_ins.drawn(),
        )
    }

    fn track_pending_stand_in<T>(
        &self,
        source: RetainedSource,
        pending: &[PendingRetained],
        draw: impl FnOnce() -> T,
    ) -> T {
        let entry = match source {
            RetainedSource::Pending(index) => pending.get(index),
            RetainedSource::Cached(_) => None,
        };
        let before = entry.map(|_| self.retained_draw_stand_ins());
        let result = draw();
        if let (Some(entry), Some(before)) = (entry, before)
            && self.retained_draw_stand_ins() != before
        {
            entry.drew_stand_in.set(true);
        }
        result
    }

    #[cold]
    #[inline(never)]
    fn finish_pending_retained(&mut self, scratch: &mut PassScratch, drawn_ok: bool) {
        if drawn_ok && !self.depth_gate.stayed_closed() {
            for pending in scratch.pending_retained.drain(..) {
                if pending.cacheable && !pending.drew_stand_in.get() {
                    self.frame_txn
                        .stage_retained_chunk(pending.key, pending.chunk);
                }
            }
        } else {
            scratch.pending_retained.clear();
        }
    }

    #[cold]
    #[inline(never)]
    fn prefetch_retained_glyphs(
        &self,
        batch: &RetainedGlyphsBatch,
        pending: &[PendingRetained],
        request: (PassDepth, CompileLane),
        awaited: &mut impl FnMut(Pending<wgpu::RenderPipeline>),
    ) {
        if let Some(chunk) = self.resolve_retained(batch.source, pending) {
            self.pipelines.prefetch_glyph_quads(
                chunk.glyph_draws[batch.draws.clone()]
                    .iter()
                    .map(|draw| draw.quads),
                request,
                awaited,
            );
        }
    }

    pub(super) fn resolve_retained<'r>(
        &'r self,
        source: RetainedSource,
        pending: &'r [PendingRetained],
    ) -> Option<&'r RetainedChunk> {
        match source {
            RetainedSource::Cached(key) => self.retained_chunks.lookup(key),
            RetainedSource::Pending(index) => pending.get(index).map(|entry| &entry.chunk),
        }
    }

    #[inline]
    fn draw_interiors_prepass(
        &mut self,
        pass: &mut TrackedPass<'_, '_>,
        frame: PassFrame,
        batches: &[Batch],
        cmds: PassCmds<'_>,
        pending_retained: &[PendingRetained],
    ) -> Result<(), String> {
        if !frame.depth.is_on() {
            return Ok(());
        }
        pass.begin_kind(DrawKind::Shapes);
        for batch in batches.iter().rev() {
            self.draw_shape_batch(
                pass,
                batch,
                (cmds.arena, cmds.retained_shapes, pending_retained),
                None,
                frame,
                RunStage::Interiors,
            )?;
        }
        Ok(())
    }

    fn draw_batches(
        &mut self,
        pass: &mut TrackedPass<'_, '_>,
        frame: PassFrame,
        (batches, segments): (&[Batch], PassSegments<'_>),
        cmds: PassCmds<'_>,
        (buffers, pending_retained): (&PassBuffers, &[PendingRetained]),
    ) -> Result<(), String> {
        self.draw_interiors_prepass(pass, frame, batches, cmds, pending_retained)?;
        let meshes = buffers.run_meshes(cmds.meshes);
        let mut order = in_draw_order(batches, cmds).peekable();
        while let Some(batch) = order.next() {
            pass.begin_kind(batch.kind());
            match batch {
                Batch::StoreRun { .. } | Batch::Arena { .. } | Batch::RetainedShapes(_) => {
                    self.draw_shape_batch(
                        pass,
                        batch,
                        (cmds.arena, cmds.retained_shapes, pending_retained),
                        meshes,
                        frame,
                        RunStage::Paint,
                    )?;
                }
                Batch::Images {
                    cmds: range,
                    blend_mode,
                    uniform_slot,
                    scissor,
                } => {
                    let slot = buffers
                        .images
                        .as_ref()
                        .ok_or_else(|| "image batch without an image slot".to_string())?;
                    self.draw_image_cmds(
                        pass,
                        slot,
                        *uniform_slot,
                        (cmds.images, range.clone()),
                        (*blend_mode, frame),
                        *scissor,
                    )?;
                }
                Batch::Glyphs {
                    cmds: range,
                    uniform_slot,
                    scissor,
                } => self.draw_glyphs_batch(
                    pass,
                    buffers,
                    &cmds.glyphs[range.clone()],
                    (*uniform_slot, *scissor),
                    frame,
                )?,
                Batch::RetainedGlyphs(index) => {
                    self.draw_retained_glyphs_batch(
                        pass,
                        &cmds.retained_glyphs[*index as usize],
                        pending_retained,
                        frame,
                    )?;
                }
                Batch::Shadows { .. } | Batch::Composite(..) => {
                    self.draw_joined(pass, frame, (batch, &mut order), segments, buffers)?;
                }
                Batch::Shader(..) | Batch::Projective(..) | Batch::Instant(..) => {
                    self.draw_layer(pass, frame, batch, segments, buffers)?;
                }
            }
        }
        if let Some(breaks) = pass.breaks() {
            self.frame_stats.add_batch_breaks(breaks);
        }
        Ok(())
    }

    // Draws `batch` with those of `rest` that one draw takes too.
    fn draw_joined<'a>(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        frame: PassFrame,
        (batch, rest): (&'a Batch, &mut Peekable<impl Iterator<Item = &'a Batch>>),
        segments: PassSegments<'_>,
        buffers: &PassBuffers,
    ) -> Result<(), String> {
        match batch {
            Batch::Shadows {
                instances,
                uniform_slot,
                scissor,
                ..
            } => {
                let instances = instances.start..joined_shadows(rest, batch);
                let buffer = buffers
                    .shadows
                    .as_ref()
                    .ok_or_else(|| "shadow batch without shadow instances".to_string())?;
                self.draw_shadow_instances(pass, buffer, *uniform_slot, instances, *scissor, frame)
            }
            Batch::Composite(slot, prepared) => {
                let texture = slot.bind_group(segments)?;
                let instances = joined_layers(rest, (prepared, texture), segments);
                self.effect_renderer.draw_prepared_composite(
                    pass,
                    (&self.device, frame.size),
                    (prepared, instances),
                    (texture, buffers.layers.as_ref()),
                );
                self.frame_stats.add_draw_calls(1);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn draw_glyphs_batch(
        &mut self,
        pass: &mut TrackedPass<'_, '_>,
        buffers: &PassBuffers,
        glyphs: &[crate::render::GlyphDrawCmd],
        (uniform_slot, scissor): (usize, Option<(u32, u32, u32, u32)>),
        frame: PassFrame,
    ) -> Result<(), String> {
        let stand_in = self
            .pipelines
            .instant_stand_in(frame.depth, InstantBlend::SrcOver);
        let shared = (
            buffers.shared_glyphs(GlyphKind::Plain, stand_in),
            buffers.shared_glyphs(GlyphKind::Turned, stand_in),
        );
        self.draw_glyph_cmds(pass, shared, uniform_slot, glyphs, scissor, frame)
    }

    #[cold]
    #[inline(never)]
    fn draw_retained_glyphs_batch(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        batch: &RetainedGlyphsBatch,
        pending_retained: &[PendingRetained],
        frame: PassFrame,
    ) -> Result<(), String> {
        let chunk = self
            .resolve_retained(batch.source, pending_retained)
            .ok_or_else(|| "retained glyph batch missing chunk".to_string())?;
        self.track_pending_stand_in(batch.source, pending_retained, || {
            self.draw_retained_glyphs(
                pass,
                chunk,
                batch.draws.clone(),
                batch.uniform_slot,
                batch.scissor,
                frame,
            )
        })
    }

    // Draws a layer's batch: its composite through a runtime shader or
    // tilted, or the instant triangles standing in for it; other batches
    // draw nothing here.
    fn draw_layer(
        &mut self,
        pass: &mut TrackedPass<'_, '_>,
        frame: PassFrame,
        batch: &Batch,
        segments: PassSegments<'_>,
        buffers: &PassBuffers,
    ) -> Result<(), String> {
        let target_size = frame.size;
        match batch {
            Batch::Shader(slot, prepared) => {
                self.effect_renderer.draw_prepared_shader_src_over(
                    pass,
                    target_size,
                    prepared,
                    slot.bind_group(segments)?,
                );
                self.frame_stats.add_draw_calls(1);
            }
            Batch::Projective(slot, prepared) => {
                self.effect_renderer.draw_prepared_projective_composite(
                    pass,
                    (&self.device, target_size),
                    prepared,
                    slot.bind_group(segments)?,
                );
            }
            Batch::Instant(slot, draw) => {
                let texture = slot.map(|slot| slot.bind_group(segments)).transpose()?;
                let context = (&self.viewport_uniforms, self.frame_stats.as_ref());
                let laid = buffers.instant.as_ref();
                return self
                    .pipelines
                    .draw_instant(pass, (frame, draw, texture), laid, context);
            }
            _ => {}
        }
        Ok(())
    }

    /// Begins the pass `encode_pass` records into, with a depth buffer when
    /// its opaque interiors go down first.
    fn begin_scene_pass<'p, C: FrameCommandRecorder>(
        &mut self,
        recorder: &'p mut C,
        label: &'static str,
        target: PassTarget<'_>,
        load_op: wgpu::LoadOp<wgpu::Color>,
        depth: PassDepth,
    ) -> wgpu::RenderPass<'p> {
        if depth.is_on() {
            self.frame_stats
                .depth_passes
                .set(self.frame_stats.depth_passes.get() + 1);
            let depth_view = self
                .depth_targets
                .interior(&self.device, (target.width, target.height));
            recorder.begin_depth_pass(label, target.view, load_op, &depth_view)
        } else {
            recorder.begin_color_pass(label, target.view, load_op)
        }
    }

    /// Records one shape batch's stage; other batches draw nothing here.
    /// An arena batch's draws are ranges of `arena`.
    fn draw_shape_batch(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        batch: &Batch,
        (arena, retained_shapes, pending_retained): (
            &[RunDrawCall],
            &[RetainedShapesBatch],
            &[PendingRetained],
        ),
        meshes: Option<crate::mesh_fallback::RunMeshes<'_>>,
        frame: PassFrame,
        stage: RunStage,
    ) -> Result<(), String> {
        let meshes = meshes.map(|meshes| (meshes, frame.depth));
        match batch {
            Batch::StoreRun { batch, scissor } => {
                match stage_scissor(frame.scissor(*scissor), batch.clip, stage) {
                    Some(scissor) => {
                        self.draw_store_run(pass, batch, arena, scissor, stage, meshes)
                    }
                    None => Ok(()),
                }
            }
            Batch::Arena {
                chunk,
                uniform_slot,
                paint,
                interiors,
                scissor,
                clip,
            } => {
                let draws = match stage {
                    RunStage::Paint => paint.clone(),
                    RunStage::Interiors => match interiors {
                        Some(interiors) => interiors.clone(),
                        None => return Ok(()),
                    },
                };
                let Some(scissor) = stage_scissor(frame.scissor(*scissor), *clip, stage) else {
                    return Ok(());
                };
                let meshes = meshes.map(|(meshes, depth)| (meshes.of(draws.clone()), depth));
                let calls = RunCalls {
                    uniform_slot: *uniform_slot,
                    draws: &arena[draws],
                    scissor,
                    stage,
                    meshes,
                };
                self.draw_arena(pass, *chunk, calls)
            }
            Batch::RetainedShapes(index) => self.draw_retained_shapes_batch(
                pass,
                &retained_shapes[*index as usize],
                (arena, pending_retained),
                meshes,
                (frame, stage),
            ),
            _ => Ok(()),
        }
    }

    #[cold]
    #[inline(never)]
    fn draw_retained_shapes_batch(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        batch: &RetainedShapesBatch,
        (arena, pending_retained): (&[RunDrawCall], &[PendingRetained]),
        meshes: Option<(crate::mesh_fallback::RunMeshes<'_>, PassDepth)>,
        (frame, stage): (PassFrame, RunStage),
    ) -> Result<(), String> {
        let draws = match stage {
            RunStage::Paint => batch.draws.clone(),
            RunStage::Interiors => match &batch.interiors {
                Some(interiors) => interiors.clone(),
                None => return Ok(()),
            },
        };
        let Some(scissor) = stage_scissor(frame.scissor(batch.scissor), batch.clip, stage) else {
            return Ok(());
        };
        let chunk = self
            .resolve_retained(batch.source, pending_retained)
            .ok_or_else(|| "retained shape batch missing chunk".to_string())?;
        let meshes = meshes.map(|(meshes, depth)| (meshes.of(draws.clone()), depth));
        let calls = RunCalls {
            uniform_slot: batch.uniform_slot,
            draws: &arena[draws.clone()],
            scissor,
            stage,
            meshes,
        };
        self.track_pending_stand_in(batch.source, pending_retained, || {
            self.draw_retained_shapes(pass, chunk, (batch.subchunk, &arena[draws]), calls)
        })
    }
}
