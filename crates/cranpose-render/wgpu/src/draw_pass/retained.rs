// Compilation and replay of retained flat-subtree chunks inside `PassPrep`.

mod span_compiler;
pub(super) mod span_held;

use std::{cell::Cell, ops::Range};

use cranpose_ui_graphics::{FRAGMENT_KIND_ARC, RecordLane, Rect};
use smallvec::SmallVec;
pub(super) use span_compiler::PendingRetained;
use span_compiler::{
    FirstOpReadiness, SpanCompiler, SpanGlyphs, SpanMark, StagedSubchunk, collect_span_glyphs,
    demote_span_batches, first_op_ready, locate_span_in_segment,
};

use super::{
    ArenaClip, Batch, FirstRun, GlyphLane, Item, PassItems, PassPrep, PassScratch, PassSegment,
    SegmentBinding, SegmentRun, ShapeLane,
    batch::{RetainedGlyphsBatch, RetainedShapesBatch, RetainedSource},
    held_run::HeldRun,
    item::ShapeItem,
    op_items::{Texts, merge_items},
    shape_reach::RunReach,
};
use crate::{
    frame_graph::FrameCommandRecorder,
    render::{GpuRenderer, RunTier, ShapePipelineKey, ViewportUniformParams},
    retained_pass::{
        RetainedChunk, RetainedChunkKey, RetainedChunkRef, RetainedSpan, RetainedStep,
        upload_retained_glyphs,
    },
};

#[expect(clippy::multiple_inherent_impl, reason = "retained replay in its file")]
impl<'s, C: FrameCommandRecorder> PassPrep<'_, 's, C> {
    #[inline]
    pub(super) fn can_use_retained_spans(
        &self,
        segment: &PassSegment<'_>,
        ablation: crate::ablation::Ablation,
    ) -> bool {
        !self.mixed_turns
            && self.depth_keys.is_none()
            && !segment.scene.retained_spans().is_empty()
            && segment.transform.is_identity()
            && segment.offset == [0.0, 0.0]
            && segment.scissor.is_none()
            && !ablation.text
            && !segment.ops.is_empty()
    }

    #[cold]
    #[inline(never)]
    fn prepare_plain_slice(
        &mut self,
        renderer: &mut GpuRenderer,
        segment: &PassSegment<'s>,
        (op_range, comp_range): (Range<usize>, Range<usize>),
        run: &SegmentRun<'s, '_>,
        viewport_rect: Rect,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let sub = PassSegment {
            ops: &segment.ops[op_range.clone()],
            composites: &segment.composites[comp_range],
            first_run_window: (op_range.start == 0)
                .then(|| segment.first_run_window.clone())
                .flatten(),
            ops_scope: segment.ops_scope.slice(op_range),
            ..segment.clone()
        };
        let mut items = merge_items(
            &sub,
            viewport_rect,
            self.target_size(),
            Texts::under(&renderer.ablation),
        )
        .peekable();
        self.items(renderer, &mut items, run, scratch)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn segment_retained_spans(
        &mut self,
        renderer: &mut GpuRenderer,
        segment: &PassSegment<'s>,
        run: &SegmentRun<'s, '_>,
        viewport_rect: Rect,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let mut op_cursor = 0usize;
        let mut comp_cursor = 0usize;
        for span in segment.scene.retained_spans() {
            let Some((start, end, comp_before)) =
                locate_span_in_segment(segment, span, op_cursor, comp_cursor)
            else {
                continue;
            };
            if op_cursor < start || comp_cursor < comp_before {
                self.prepare_plain_slice(
                    renderer,
                    segment,
                    (op_cursor..start, comp_cursor..comp_before),
                    run,
                    viewport_rect,
                    scratch,
                )?;
                if scratch.retained_miss {
                    return Ok(());
                }
            }
            self.compile_retained_span(renderer, span, start..end, run, viewport_rect, scratch)?;
            if scratch.retained_miss {
                return Ok(());
            }
            op_cursor = end;
            comp_cursor = comp_before;
        }
        if op_cursor < segment.ops.len() || comp_cursor < segment.composites.len() {
            self.prepare_plain_slice(
                renderer,
                segment,
                (
                    op_cursor..segment.ops.len(),
                    comp_cursor..segment.composites.len(),
                ),
                run,
                viewport_rect,
                scratch,
            )?;
        }
        Ok(())
    }

    fn load_retained_subchunk(
        &mut self,
        renderer: &GpuRenderer,
        key: RetainedChunkKey,
        subchunk: usize,
        starts: &mut [Option<usize>],
    ) -> usize {
        if let Some(start) = starts[subchunk] {
            return start;
        }
        let start = self.arena_draws.len();
        let chunk = renderer
            .retained_chunks
            .lookup(key)
            .expect("retained chunk stays resident for the pass");
        debug_assert_eq!(
            chunk.compiled_depth, self.depth,
            "retained chunk depth matches pass"
        );
        for draw in &chunk.subchunks[subchunk].draws {
            self.pipelines.add(draw.pipelines());
            self.arena_draws.push(draw.clone());
        }
        starts[subchunk] = Some(start);
        start
    }

    #[cold]
    fn replay_retained_step(
        &mut self,
        renderer: &mut GpuRenderer,
        (key, binding, base_depth): (RetainedChunkKey, SegmentBinding, u32),
        step: RetainedStep,
        subchunk_starts: &mut [Option<usize>],
        scratch: &mut PassScratch,
    ) {
        match step {
            RetainedStep::Shapes {
                subchunk,
                paint,
                interiors,
                clip,
                rel_depth,
            } => {
                let arena_base =
                    self.load_retained_subchunk(renderer, key, subchunk, subchunk_starts);
                let uniform_slot =
                    self.retained_slot(renderer, binding, base_depth.saturating_add(rel_depth));
                let idx = u32::try_from(scratch.retained_shapes.len())
                    .expect("retained shape batches fit u32");
                scratch.retained_shapes.push(RetainedShapesBatch {
                    source: RetainedSource::Cached(key),
                    subchunk,
                    uniform_slot,
                    draws: arena_base + paint.start..arena_base + paint.end,
                    interiors: interiors.map(|r| arena_base + r.start..arena_base + r.end),
                    scissor: binding.scissor,
                    clip,
                });
                self.batches.push(Batch::RetainedShapes(idx));
            }
            RetainedStep::Glyphs { draws, rel_depth } => {
                let uniform_slot =
                    self.retained_slot(renderer, binding, base_depth.saturating_add(rel_depth));
                let idx = u32::try_from(scratch.retained_glyphs.len())
                    .expect("retained glyph batches fit u32");
                scratch.retained_glyphs.push(RetainedGlyphsBatch {
                    source: RetainedSource::Cached(key),
                    draws,
                    cmds: 0..0,
                    uniform_slot,
                    scissor: binding.scissor,
                });
                self.batches.push(Batch::RetainedGlyphs(idx));
            }
        }
    }

    // Replays a cached retained chunk by pushing its shape and glyph batches
    // with depth offsets relative to `self.depth_seq`. Signals `retained_miss`
    // if the chunk is absent or no longer compatible with the pass state.
    #[cold]
    #[inline(never)]
    pub(super) fn replay_retained_chunk(
        &mut self,
        renderer: &mut GpuRenderer,
        chunk_ref: &RetainedChunkRef,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        if !run.segment.transform.is_identity()
            || run.segment.offset != [0.0, 0.0]
            || run.slot.is_some()
            || self.mixed_turns
            || self.depth_keys.is_some()
            || renderer.ablation.text
        {
            scratch.retained_miss = true;
            return Ok(());
        }
        let atlas_gen = renderer.glyph_atlas_generation();
        let ablation = renderer.ablation;
        let Some(chunk) =
            renderer
                .retained_chunks
                .lookup_mut(chunk_ref.key, self.depth, atlas_gen, ablation)
        else {
            scratch.retained_miss = true;
            return Ok(());
        };
        let (depth_span, glyph_pixels) = (chunk.depth_span, chunk.glyph_pixels);
        let (subchunk_count, step_count) = (chunk.subchunks.len(), chunk.steps.len());
        if crate::gpu_stats::gpu_stats_enabled() && glyph_pixels > 0.0 {
            renderer.frame_stats.add_glyph_pixels(glyph_pixels);
        }
        self.flush(renderer, run.binding, scratch);
        let base_depth = self.depth_seq;
        let mut subchunk_starts: SmallVec<[Option<usize>; 4]> =
            SmallVec::from_elem(None, subchunk_count);
        for step_index in 0..step_count {
            let step = renderer
                .retained_chunks
                .lookup(chunk_ref.key)
                .expect("retained chunk stays resident for the pass")
                .steps[step_index]
                .clone();
            self.replay_retained_step(
                renderer,
                (chunk_ref.key, run.binding, base_depth),
                step,
                &mut subchunk_starts,
                scratch,
            );
        }
        if self.depth.is_on() {
            self.depth_seq = base_depth.saturating_add(depth_span);
        }
        Ok(())
    }

    fn retained_slot(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        depth_base: u32,
    ) -> usize {
        if self.depth.is_on() {
            renderer.viewport_uniforms.claim_viewport(
                &renderer.pipelines,
                ViewportUniformParams {
                    depth_base: depth_base as f32,
                    ..binding.bound
                },
            )
        } else {
            binding.uniform_slot
        }
    }

    fn prepare_unready_span(
        &mut self,
        renderer: &mut GpuRenderer,
        readiness: FirstOpReadiness,
        op_range: Range<usize>,
        run: &SegmentRun<'s, '_>,
        viewport_rect: Rect,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let prev = renderer.text.in_retained_span;
        renderer.text.in_retained_span = prev || readiness == FirstOpReadiness::WaitingPipelines;
        let result = self.prepare_plain_slice(
            renderer,
            run.segment,
            (op_range, 0..0),
            run,
            viewport_rect,
            scratch,
        );
        renderer.text.in_retained_span = prev;
        result
    }

    #[inline(never)]
    fn compile_retained_span(
        &mut self,
        renderer: &mut GpuRenderer,
        span: &RetainedSpan,
        op_range: Range<usize>,
        run: &SegmentRun<'s, '_>,
        viewport_rect: Rect,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let span_ops = &run.segment.ops[op_range.clone()];
        let Some(first) = span_ops.first() else {
            return Ok(());
        };
        let readiness = if renderer.depth_gate.stayed_closed() {
            FirstOpReadiness::WaitingPipelines
        } else {
            first_op_ready(renderer, *first, run, self.depth, &mut self.clip_scissor)
        };
        if readiness != FirstOpReadiness::Ready {
            return self.prepare_unready_span(
                renderer,
                readiness,
                op_range,
                run,
                viewport_rect,
                scratch,
            );
        }
        self.flush(renderer, run.binding, scratch);
        let mark = self.capture_span_mark(scratch);
        let mut compiler = SpanCompiler::start(renderer, self.depth, mark, scratch);
        renderer.text.in_retained_span = true;
        let mut resume_offset = span_ops.len();
        let op_view = (viewport_rect, run.segment.scale, Texts::Drawn);
        for (offset, op) in span_ops.iter().enumerate() {
            let mut items = PassItems::single_op(run.segment.scene, op, None, op_view);
            let mut consumed = true;
            for item in &mut items {
                match item {
                    Item::Run(draw, window, bounds) => {
                        consumed = self.span_run_item(
                            renderer,
                            (draw, window, bounds),
                            run,
                            &mut compiler,
                            scratch,
                        );
                    }
                    Item::Text(text, geometry) => {
                        consumed = self.span_text_item(
                            renderer,
                            (text, geometry),
                            run,
                            &mut compiler,
                            scratch,
                        );
                    }
                    _ => {
                        compiler.rejected = true;
                        consumed = false;
                    }
                }
                if compiler.rejected {
                    break;
                }
            }
            if compiler.rejected {
                resume_offset = if consumed { offset + 1 } else { offset };
                break;
            }
        }
        renderer.text.in_retained_span = false;
        self.span_flush(renderer, run.binding, &mut compiler, scratch);
        let atlas_gen_after = renderer.glyph_atlas_generation();
        if compiler.rejected
            || (!compiler.glyph_draws.is_empty() && atlas_gen_after != compiler.atlas_gen_before)
        {
            self.demote_compiled_span(renderer, compiler, scratch);
            if resume_offset < span_ops.len() {
                return self.prepare_plain_slice(
                    renderer,
                    run.segment,
                    (op_range.start + resume_offset..op_range.end, 0..0),
                    run,
                    viewport_rect,
                    scratch,
                );
            }
            return Ok(());
        }
        self.finish_compiled_span(renderer, span.key, atlas_gen_after, compiler, scratch);
        Ok(())
    }

    #[cold]
    fn capture_span_mark(&self, scratch: &PassScratch) -> SpanMark {
        SpanMark {
            batches: self.batches.len(),
            retained_shapes: scratch.retained_shapes.len(),
            retained_glyphs: scratch.retained_glyphs.len(),
            plain_glyphs: scratch.glyph_instances.plain.len(),
            glyph_cmds: scratch.glyph_cmds.len(),
            depth_seq: self.depth_seq,
        }
    }

    #[cold]
    fn demote_compiled_span(
        &mut self,
        renderer: &mut GpuRenderer,
        mut compiler: SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        debug_assert!(
            self.chunk.is_none(),
            "open chunk is flushed before demoting staged subchunks"
        );
        let mut arena_chunks: SmallVec<[usize; 4]> =
            SmallVec::with_capacity(compiler.staged_subchunks.len());
        for staged in compiler.staged_subchunks.drain(..) {
            arena_chunks.push(renderer.place_staged_ordinary_subchunk(staged.arena));
        }
        demote_span_batches(&mut self.batches, scratch, compiler.mark, &arena_chunks);
        self.chunk_clip = None;
        self.chunk_scissor = None;
        self.overlay_glyphs = None;
        scratch.span_held = Some(compiler.held);
    }

    #[cold]
    fn finish_compiled_span(
        &mut self,
        renderer: &mut GpuRenderer,
        key: RetainedChunkKey,
        atlas_gen_after: u64,
        mut compiler: SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        let mut subchunks = Vec::with_capacity(compiler.staged_subchunks.len());
        for staged in compiler.staged_subchunks.drain(..) {
            let draws = self.arena_draws[staged.draws_range].to_vec();
            let sub = renderer.upload_staged_retained_subchunk(staged.arena, draws, self.recorder);
            subchunks.push(sub);
        }
        let plain_slice = &scratch.glyph_instances.plain[compiler.mark.plain_glyphs..];
        let glyph_pixels =
            if !compiler.glyph_draws.is_empty() && crate::gpu_stats::gpu_stats_enabled() {
                let pixels: f64 = plain_slice
                    .iter()
                    .map(crate::render::GlyphInstance::pixels)
                    .sum();
                renderer.frame_stats.add_glyph_pixels(pixels);
                pixels
            } else {
                0.0
            };
        let glyph_buffer = (!compiler.glyph_draws.is_empty()).then(|| {
            let (device, upload) = (&renderer.device, renderer.copy_free);
            let (buffer, bytes, stats) =
                upload_retained_glyphs(device, upload, plain_slice, self.recorder);
            renderer.frame_stats.record_command_stats(stats);
            (buffer, bytes)
        });
        scratch
            .glyph_instances
            .plain
            .truncate(compiler.mark.plain_glyphs);
        scratch.glyph_cmds.truncate(compiler.mark.glyph_cmds);
        let depth_span = self.depth_seq.saturating_sub(compiler.mark.depth_seq);
        let chunk = RetainedChunk::new(
            subchunks,
            glyph_buffer,
            compiler.glyph_draws,
            glyph_pixels,
            compiler.steps,
            (depth_span, self.depth, atlas_gen_after, renderer.ablation),
        );
        scratch.pending_retained.push(PendingRetained {
            key,
            chunk,
            cacheable: true,
            drew_stand_in: Cell::new(false),
        });
        scratch.span_held = Some(compiler.held);
    }

    fn span_run_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (draw, window, bounds): (ShapeItem<'s>, Option<FirstRun>, Rect),
        run: &SegmentRun<'s, '_>,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) -> bool {
        if let Some(run_draw) = draw.as_run()
            && (renderer.run_is_stored(run_draw)
                || (compiler.trig_fill
                    && run_draw.segment_records().any(|segment| {
                        segment.lane == RecordLane::Shapes
                            && segment.kinds & (1 << FRAGMENT_KIND_ARC) != 0
                    })))
        {
            compiler.rejected = true;
            return false;
        }
        let mut reach = RunReach::new(draw, bounds, run);
        let lane = if compiler.held.is_empty() {
            ShapeLane::Chunk
        } else {
            compiler.held.place_shapes(reach.get())
        };
        match lane {
            ShapeLane::Chunk => {}
            ShapeLane::Behind(held) => {
                compiler.held.hold_shapes(held);
                self.held_runs
                    .push(HeldRun::new((draw, window, bounds), run));
                return true;
            }
            ShapeLane::Flush => {
                self.span_draw_held(renderer, run.binding, compiler, scratch);
                if compiler.rejected {
                    return false;
                }
            }
        }
        let (snapped, window) = FirstRun::split(window);
        if let Some(color) = snapped {
            if !self.span_append_run(renderer, 0..1, &mut reach, (compiler, scratch), true) {
                return false;
            }
            renderer.run_store.recolor_last_arena_body(color);
            if draw.record_count() <= 1 {
                return true;
            }
            return self.span_append_run(renderer, window, &mut reach, (compiler, scratch), false);
        }
        self.span_append_run(renderer, window, &mut reach, (compiler, scratch), true)
    }

    #[cold]
    fn span_append_into_chunk(
        &mut self,
        renderer: &mut GpuRenderer,
        open: usize,
        window: Range<u32>,
        segment_clip: crate::render::SegmentClip,
        reach: &mut RunReach<'_, 's, '_>,
    ) -> crate::run_store::Appended {
        let (draw, run) = (reach.draw, reach.run);
        let placement = draw.placement();
        let space = run.space();
        let turn = space.viewport.transform;
        let (turns, snap) = (run.turns, run.snap);
        let (ablation, depth) = (renderer.ablation.shape, self.depth);
        let depth_skip = self.depth_seq - self.chunk_base;
        let shape_pipelines = &mut renderer.pipelines.shape_pipelines;
        match draw {
            ShapeItem::Run(run_draw) => renderer.run_store.append_arena(
                open,
                run_draw,
                window,
                (space.scale, turn, run.shift, depth_skip),
                (
                    |segment: &_| {
                        ShapePipelineKey::of_run(
                            segment,
                            placement,
                            RunTier::Arena,
                            ablation,
                            turns,
                            (depth, segment_clip),
                            snap,
                        )
                    },
                    |key| shape_pipelines.path_layout(key),
                ),
                (&mut self.pipelines, &mut || {
                    self.unpainted.oldest_draw(reach)
                }),
            ),
            ShapeItem::Solid(solid) => renderer.run_store.append_arena_solid(
                open,
                solid,
                (space.scale, &turn, run.shift, depth_skip),
                ShapePipelineKey::of_solid_fill(ablation, turns, (depth, segment_clip)),
                (&mut self.pipelines, &mut || {
                    self.unpainted.oldest_draw(reach)
                }),
            ),
        }
    }

    #[cold]
    fn span_append_run(
        &mut self,
        renderer: &mut GpuRenderer,
        window: Range<u32>,
        reach: &mut RunReach<'_, 's, '_>,
        (compiler, scratch): (&mut SpanCompiler, &mut PassScratch),
        stop_on_reject: bool,
    ) -> bool {
        let (draw, run) = (reach.draw, reach.run);
        let stops = |compiler: &SpanCompiler| stop_on_reject && compiler.rejected;
        debug_assert!(run.slot.is_none(), "retained spans have no atlas slot");
        let total = draw.record_count().min(window.end);
        let mut from = window.start;
        if from >= total {
            return true;
        }
        let placement = draw.placement();
        let clip_scissor = &mut self.clip_scissor;
        let scissor = || clip_scissor.arena(placement, run.segment.scale, &run.viewport);
        let clip = ArenaClip::unslotted(placement, scissor, run.binding.scissor);
        let (paint_clip, segment_clip) = (clip.paint, clip.tested);
        debug_assert!(
            self.chunk.is_none() || run.binding.scissor == self.chunk_scissor,
            "a span's runs share one binding, and its first one opens the chunk"
        );
        self.chunk_scissor = run.binding.scissor;
        if let Some(open) = self.chunk
            && paint_clip != self.chunk_clip
        {
            self.span_cut_paint(renderer, run.binding, open, compiler, scratch);
        }
        self.chunk_clip = paint_clip;
        let mut newest = 0;
        while from < total {
            if self
                .chunk
                .is_some_and(|open| !draw.arena_accepts(renderer, open))
            {
                self.span_close_chunk(renderer, run.binding, compiler, scratch);
                if stops(compiler) && from == 0 {
                    return false;
                }
            }
            let open = self.chunk.unwrap_or_else(|| self.open_chunk(renderer));
            let taken =
                self.span_append_into_chunk(renderer, open, from..total, segment_clip, reach);
            if taken.records == 0 {
                if !self.retry_or_reject(renderer, open, from) {
                    // The pass already failed. Demotion must skip this op.
                    compiler.rejected = true;
                    return true;
                }
                self.span_close_chunk(renderer, run.binding, compiler, scratch);
                if stops(compiler) && from == 0 {
                    return false;
                }
                continue;
            }
            newest = taken.newest;
            from += taken.records;
        }
        self.unpainted.mark(reach, newest);
        true
    }

    fn span_text_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (text, geometry): (&'s crate::scene::TextDraw, (Rect, f32)),
        run: &SegmentRun<'s, '_>,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) -> bool {
        debug_assert!(run.slot.is_none(), "retained spans have no atlas slot");
        let glyph_start = scratch.glyph_cmds.len();
        let instance_start = scratch.glyph_instances.plain.len();
        let mut parts = renderer.draw_parts();
        let drew_glyphs = parts.text.append_retained_text_glyph_draws(
            (text, geometry),
            (&run.viewport, self.depth),
            run.segment.scale,
            &mut scratch.glyph_instances,
            &mut scratch.glyph_cmds,
            &mut parts.upload,
        );
        if drew_glyphs {
            let glyph_end = scratch.glyph_cmds.len();
            if glyph_start < glyph_end {
                let at = (instance_start, glyph_start);
                let mut held = glyph_start..glyph_end;
                match compiler
                    .held
                    .place_glyphs(&scratch.glyph_cmds[held.clone()])
                {
                    GlyphLane::Front => {}
                    GlyphLane::Behind => {
                        compiler.held.hold_behind(&scratch.glyph_cmds[held]);
                        scratch
                            .glyph_instances
                            .hold_behind(&mut scratch.glyph_cmds, at);
                        return true;
                    }
                    GlyphLane::Flush => {
                        scratch.glyph_instances.park(&mut scratch.glyph_cmds, at);
                        self.span_draw_held(renderer, run.binding, compiler, scratch);
                        held = scratch.glyph_instances.unpark(&mut scratch.glyph_cmds);
                    }
                }
                compiler.held.hold(&mut scratch.glyph_cmds, held);
            }
            return true;
        }
        compiler.rejected = true;
        false
    }

    #[cold]
    fn span_cut_paint(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        open: usize,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        self.unpainted.clear();
        let paint_start = self.arena_draws.len();
        renderer.cut_arena(open, &mut self.arena_draws);
        let end = self.arena_draws.len();
        self.mesh_arena(renderer, binding, paint_start..end);
        if end > paint_start {
            let uniform_slot = self.chunk_uniform_slot(renderer, binding);
            let subchunk = compiler.staged_subchunks.len();
            if !compiler.rejected {
                let rel_paint = (paint_start - self.chunk_start)..(end - self.chunk_start);
                compiler.steps.push(RetainedStep::Shapes {
                    subchunk,
                    paint: rel_paint,
                    interiors: None,
                    clip: self.chunk_clip,
                    rel_depth: self.chunk_base.saturating_sub(compiler.mark.depth_seq),
                });
            }
            let idx = u32::try_from(scratch.retained_shapes.len())
                .expect("retained shape batches fit u32");
            scratch.retained_shapes.push(RetainedShapesBatch {
                source: RetainedSource::Pending(compiler.pending_index),
                subchunk,
                uniform_slot,
                draws: paint_start..end,
                interiors: None,
                scissor: self.chunk_scissor,
                clip: self.chunk_clip,
            });
            self.batches.push(Batch::RetainedShapes(idx));
        }
    }

    #[cold]
    fn span_close_chunk(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        let Some(open) = self.chunk.take() else {
            return;
        };
        self.unpainted.clear();
        let records = renderer.open_arena_records();
        let paint_start = self.arena_draws.len();
        renderer.cut_arena(open, &mut self.arena_draws);
        let end = self.arena_draws.len();
        self.mesh_arena(renderer, binding, paint_start..end);
        let total_draws = end - self.chunk_start;
        if total_draws == 0 {
            renderer.run_store.discard_open_arena(open);
            return;
        }
        if !compiler.rejected && compiler.check_pipelines {
            let shapes = &renderer.pipelines.shape_pipelines;
            let depth_on = self.depth.is_on();
            let ready = self.arena_draws[self.chunk_start..end].iter().all(|draw| {
                shapes.is_exact_ready(draw.key)
                    && (!depth_on
                        || !draw.occluders
                        || draw
                            .key
                            .interior()
                            .is_none_or(|interior| shapes.is_exact_ready(interior)))
            });
            if !ready {
                compiler.rejected = true;
            }
        }
        let Some(arena) =
            crate::run_store::retained::take_staged_arena(&mut renderer.run_store, open)
        else {
            return;
        };
        let subchunk_index = compiler.staged_subchunks.len();
        compiler.staged_subchunks.push(StagedSubchunk {
            arena,
            draws_range: self.chunk_start..end,
        });
        let uniform_slot = self.chunk_uniform_slot(renderer, binding);
        let rel_depth = self.chunk_base.saturating_sub(compiler.mark.depth_seq);
        if self.depth.is_on() {
            self.depth_seq = self.depth_seq.saturating_add(records);
        }
        if !compiler.rejected {
            compiler.steps.push(RetainedStep::Shapes {
                subchunk: subchunk_index,
                paint: (paint_start - self.chunk_start)..total_draws,
                interiors: Some(0..total_draws),
                clip: self.chunk_clip,
                rel_depth,
            });
        }
        let idx =
            u32::try_from(scratch.retained_shapes.len()).expect("retained shape batches fit u32");
        scratch.retained_shapes.push(RetainedShapesBatch {
            source: RetainedSource::Pending(compiler.pending_index),
            subchunk: subchunk_index,
            uniform_slot,
            draws: paint_start..end,
            interiors: Some(self.chunk_start..end),
            scissor: self.chunk_scissor,
            clip: self.chunk_clip,
        });
        self.batches.push(Batch::RetainedShapes(idx));
    }

    #[cold]
    fn span_draw_held(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        let open_base = self.chunk.map(|open| {
            self.span_cut_paint(renderer, binding, open, compiler, scratch);
            self.depth_seq.saturating_add(renderer.open_arena_records())
        });
        let held = compiler.held.take();
        let behind = held.behind;
        if let Some(cmds) = held.glyphs {
            self.span_push_glyphs(renderer, binding, cmds, open_base, compiler, scratch);
        }
        if behind {
            self.span_draw_behind(renderer, binding, compiler, scratch);
        }
    }

    #[cold]
    fn span_draw_behind(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        let mut runs = std::mem::take(&mut self.held_runs);
        for mut held in runs.drain(..) {
            let (snapped, window) = FirstRun::split(held.window.take());
            let run = held.as_run();
            let mut reach = RunReach::new(held.draw, held.bounds, &run);
            if let Some(color) = snapped {
                self.span_append_run(renderer, 0..1, &mut reach, (compiler, scratch), false);
                renderer.run_store.recolor_last_arena_body(color);
            }
            if held.draw.record_count() > window.start {
                self.span_append_run(renderer, window, &mut reach, (compiler, scratch), false);
            }
        }
        self.held_runs = runs;
        let base = self.chunk.map(|open| {
            self.span_cut_paint(renderer, binding, open, compiler, scratch);
            self.depth_seq.saturating_add(renderer.open_arena_records())
        });
        if scratch.glyph_instances.holds_behind() {
            let cmds = scratch
                .glyph_instances
                .release_behind(&mut scratch.glyph_cmds);
            self.span_push_glyphs(renderer, binding, cmds, base, compiler, scratch);
        }
    }

    #[cold]
    fn span_flush(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        if self.chunk.is_some() && compiler.held.has_behind() {
            self.span_draw_held(renderer, binding, compiler, scratch);
        }
        let held = compiler.held.take();
        let behind = held.behind;
        let glyphs = held
            .glyphs
            .map(|cmds| collect_span_glyphs(cmds, compiler, scratch));
        self.span_close_chunk(renderer, binding, compiler, scratch);
        if let Some(glyphs) = glyphs {
            self.span_emit_glyphs(renderer, binding, glyphs, None, compiler, scratch);
        }
        if behind {
            self.span_draw_behind(renderer, binding, compiler, scratch);
            self.span_close_chunk(renderer, binding, compiler, scratch);
        }
    }

    #[cold]
    fn span_emit_glyphs(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        glyphs: SpanGlyphs,
        base: Option<u32>,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        let empty = match &glyphs {
            SpanGlyphs::Retained { draws, .. } => draws.is_empty(),
            SpanGlyphs::Ordinary(cmds) => cmds.is_empty(),
        };
        if empty {
            return;
        }
        let place = if self.depth.is_on() {
            base.unwrap_or_else(|| self.next_place())
        } else {
            0
        };
        let uniform_slot = self.retained_slot(renderer, binding, place);
        match glyphs {
            SpanGlyphs::Retained { draws, cmds } => {
                let rel_depth = if self.depth.is_on() {
                    place.saturating_sub(compiler.mark.depth_seq)
                } else {
                    0
                };
                compiler.steps.push(RetainedStep::Glyphs {
                    draws: draws.clone(),
                    rel_depth,
                });
                let idx = u32::try_from(scratch.retained_glyphs.len())
                    .expect("retained glyph batches fit u32");
                scratch.retained_glyphs.push(RetainedGlyphsBatch {
                    source: RetainedSource::Pending(compiler.pending_index),
                    draws,
                    cmds,
                    uniform_slot,
                    scissor: binding.scissor,
                });
                self.batches.push(Batch::RetainedGlyphs(idx));
            }
            SpanGlyphs::Ordinary(cmds) => {
                self.batches.push(Batch::Glyphs {
                    cmds,
                    uniform_slot,
                    scissor: binding.scissor,
                });
            }
        }
    }

    #[cold]
    fn span_push_glyphs(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        cmds: Range<usize>,
        base: Option<u32>,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        let glyphs = collect_span_glyphs(cmds, compiler, scratch);
        self.span_emit_glyphs(renderer, binding, glyphs, base, compiler, scratch);
    }
}
