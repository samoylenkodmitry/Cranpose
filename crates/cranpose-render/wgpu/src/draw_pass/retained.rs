// Compilation and replay of retained flat-subtree chunks inside `PassPrep`.

mod span_compiler;
pub(super) mod span_held;

use std::{cell::Cell, ops::Range};

use cranpose_ui_graphics::Rect;
use smallvec::SmallVec;
pub(super) use span_compiler::PendingRetained;
use span_compiler::{
    SpanCompiler, SpanMark, first_op_ready, locate_span_in_segment, span_op_eligible,
};

use super::{
    Batch, FirstRun, GlyphLane, Item, OpItems, PassPrep, PassScratch, PassSegment, SegmentBinding,
    SegmentRun, ShapeLane,
    batch::{RetainedGlyphsBatch, RetainedShapesBatch, RetainedSource},
    held_run::HeldRun,
    op_items::{Texts, merge_items},
    shape_reach::RunReach,
};
use crate::{
    frame_graph::FrameCommandRecorder,
    render::{
        GlyphDrawStep, GlyphDraws, GlyphQuads, GpuRenderer, RunTier, SegmentClip, ShapePipelineKey,
        ViewportUniformParams,
    },
    retained_pass::{
        RetainedChunk, RetainedChunkKey, RetainedChunkRef, RetainedGlyphDraw, RetainedSpan,
        RetainedStep, upload_retained_glyphs,
    },
    scene::RunDraw,
};

// Distinct iterator wrapper so cold retained fallback calls to `PassPrep::items`
// keep the hot `PassPrep::segment` instantiation single-caller and inlined.
struct ColdItems<I>(I);

impl<I: Iterator> Iterator for ColdItems<I> {
    type Item = I::Item;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}

impl<'s, C: FrameCommandRecorder> PassPrep<'_, 's, C> {
    #[inline]
    pub(super) fn can_use_retained_spans(
        &self,
        segment: &PassSegment<'_>,
        ablation: crate::ablation::Ablation,
    ) -> bool {
        !self.mixed_turns
            && self.depth_keys.is_none()
            && !segment.scene.retained_spans.is_empty()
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
        segment: &'s PassSegment<'s>,
        (op_range, comp_range): (Range<usize>, Range<usize>),
        run: &SegmentRun<'s, 's>,
        viewport_rect: Rect,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let sub = PassSegment {
            ops: &segment.ops[op_range.clone()],
            composites: &segment.composites[comp_range],
            first_run_window: (op_range.start == 0)
                .then(|| segment.first_run_window.clone())
                .flatten(),
            ..segment.clone()
        };
        let mut items = ColdItems(merge_items(
            &sub,
            viewport_rect,
            self.target_size(),
            Texts::under(&renderer.ablation),
        ))
        .peekable();
        self.items(renderer, &mut items, run, scratch)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn segment_retained_spans(
        &mut self,
        renderer: &mut GpuRenderer,
        segment: &'s PassSegment<'s>,
        run: &SegmentRun<'s, 's>,
        viewport_rect: Rect,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let mut op_cursor = 0usize;
        let mut comp_cursor = 0usize;
        for span in &segment.scene.retained_spans {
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
        debug_assert_eq!(chunk.compiled_depth, self.depth);
        for draw in &chunk.subchunks[subchunk].draws {
            self.pipelines.add(draw.key);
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

    #[cold]
    fn compile_retained_span(
        &mut self,
        renderer: &mut GpuRenderer,
        span: &RetainedSpan,
        op_range: Range<usize>,
        run: &SegmentRun<'s, 's>,
        viewport_rect: Rect,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let span_ops = &run.segment.ops[op_range.clone()];
        let Some(first) = span_ops.first() else {
            return Ok(());
        };
        if renderer.depth_gate.stayed_closed()
            || !first_op_ready(renderer, first, run, self.depth, &mut self.clip_scissor)
        {
            return self.prepare_plain_slice(
                renderer,
                run.segment,
                (op_range, 0..0),
                run,
                viewport_rect,
                scratch,
            );
        }
        self.flush(renderer, run.binding, scratch);
        let mark = self.capture_span_mark(scratch);
        let mut compiler = SpanCompiler::start(renderer, self.depth, mark, scratch);
        for op in span_ops {
            if !span_op_eligible(renderer, run.segment.scene, op) {
                compiler.aborted = true;
                break;
            }
            let mut items = OpItems::of(
                run.segment.scene,
                op,
                None,
                (viewport_rect, run.segment.scale, Texts::Drawn),
            );
            for item in &mut items {
                match item {
                    Item::Run(draw, window, bounds) => {
                        self.span_run_item(
                            renderer,
                            (draw, window, bounds),
                            run,
                            &mut compiler,
                            scratch,
                        );
                    }
                    Item::Text(text, geometry) => {
                        self.span_text_item(
                            renderer,
                            (text, geometry),
                            run,
                            &mut compiler,
                            scratch,
                        )?;
                    }
                    _ => compiler.aborted = true,
                }
                if compiler.aborted {
                    break;
                }
            }
            if compiler.aborted {
                break;
            }
        }
        if !compiler.aborted {
            self.span_flush(renderer, run.binding, &mut compiler, scratch);
        }
        let atlas_gen_after = renderer.glyph_atlas_generation();
        if compiler.aborted
            || (!compiler.glyph_draws.is_empty() && atlas_gen_after != compiler.atlas_gen_before)
        {
            self.abort_compiled_span(renderer, compiler, scratch);
            return self.prepare_plain_slice(
                renderer,
                run.segment,
                (op_range, 0..0),
                run,
                viewport_rect,
                scratch,
            );
        }
        self.finish_compiled_span(renderer, span.key, atlas_gen_after, compiler, scratch);
        Ok(())
    }

    #[cold]
    fn capture_span_mark(&self, scratch: &PassScratch) -> SpanMark {
        SpanMark {
            batches: self.batches.len(),
            arena_draws: self.arena_draws.len(),
            held_runs: self.held_runs.len(),
            retained_shapes: scratch.retained_shapes.len(),
            retained_glyphs: scratch.retained_glyphs.len(),
            plain_glyphs: scratch.glyph_instances.plain.len(),
            turned_glyphs: scratch.glyph_instances.turned.len(),
            glyph_cmds: scratch.glyph_cmds.len(),
            depth_seq: self.depth_seq,
        }
    }

    #[cold]
    fn abort_compiled_span(
        &mut self,
        renderer: &mut GpuRenderer,
        compiler: SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        if let Some(open) = self.chunk.take() {
            renderer.run_store.discard_open_arena(open);
        }
        let mark = compiler.mark;
        self.batches.truncate(mark.batches);
        self.arena_draws.truncate(mark.arena_draws);
        self.held_runs.truncate(mark.held_runs);
        self.depth_seq = mark.depth_seq;
        self.chunk_clip = None;
        self.chunk_scissor = None;
        scratch.retained_shapes.truncate(mark.retained_shapes);
        scratch.retained_glyphs.truncate(mark.retained_glyphs);
        scratch.glyph_instances.plain.truncate(mark.plain_glyphs);
        scratch.glyph_instances.turned.truncate(mark.turned_glyphs);
        scratch.glyph_instances.discard_held();
        scratch.glyph_cmds.truncate(mark.glyph_cmds);
        scratch.span_held = Some(compiler.held);
    }

    #[cold]
    fn finish_compiled_span(
        &self,
        renderer: &mut GpuRenderer,
        key: RetainedChunkKey,
        atlas_gen_after: u64,
        compiler: SpanCompiler,
        scratch: &mut PassScratch,
    ) {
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
            let (buffer, bytes, stats) =
                upload_retained_glyphs(&renderer.device, renderer.copy_free, plain_slice);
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
            compiler.subchunks,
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

    #[cold]
    fn span_run_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (draw, window, bounds): (&'s RunDraw, Option<FirstRun>, Rect),
        run: &SegmentRun<'s, 's>,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) {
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
                return;
            }
            ShapeLane::Flush => {
                self.span_draw_held(renderer, run.binding, compiler, scratch);
                if compiler.aborted {
                    return;
                }
            }
        }
        let (snapped, window) = FirstRun::split(window);
        if let Some(color) = snapped {
            self.span_append_run(renderer, (draw, 0..1), run, (compiler, scratch));
            if compiler.aborted {
                return;
            }
            renderer.run_store.recolor_last_arena_body(color);
            if draw.record_count() <= 1 {
                return;
            }
        }
        self.span_append_run(renderer, (draw, window), run, (compiler, scratch));
    }

    #[cold]
    fn span_append_run(
        &mut self,
        renderer: &mut GpuRenderer,
        (draw, window): (&RunDraw, Range<u32>),
        run: &SegmentRun<'s, '_>,
        (compiler, scratch): (&mut SpanCompiler, &mut PassScratch),
    ) {
        debug_assert!(run.slot.is_none(), "retained spans have no atlas slot");
        let total = draw.record_count().min(window.end);
        let mut from = window.start;
        let paint_clip = self
            .clip_scissor
            .arena(&draw.placement, run.segment.scale, &run.viewport);
        let segment_clip = SegmentClip::of(&draw.placement, paint_clip.is_some());
        if self.chunk.is_some() && run.binding.scissor != self.chunk_scissor {
            self.span_close_chunk(renderer, run.binding, compiler, scratch);
            if compiler.aborted {
                return;
            }
        }
        self.chunk_scissor = run.binding.scissor;
        if let Some(open) = self.chunk
            && paint_clip != self.chunk_clip
        {
            self.span_cut_paint(renderer, run.binding, open, compiler, scratch);
        }
        self.chunk_clip = paint_clip;
        let space = run.space();
        let turn = space.viewport.transform;
        let (turns, snap) = (run.turns, run.snap);
        let (ablation, depth) = (renderer.ablation.shape, self.depth);
        let placement = &draw.placement;
        while from < total {
            if self
                .chunk
                .is_some_and(|open| !renderer.arena_accepts(open, draw))
            {
                self.span_close_chunk(renderer, run.binding, compiler, scratch);
                if compiler.aborted {
                    return;
                }
            }
            let open = match self.chunk {
                Some(open) => open,
                None => self.open_chunk(renderer),
            };
            let depth_skip = self.depth_seq - self.chunk_base;
            let taken = crate::run_store::append_retained_arena(
                &mut renderer.run_store,
                open,
                draw,
                from..total,
                (space.scale, turn, run.shift, depth_skip),
                |segment| {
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
                &mut self.pipelines,
            );
            if taken == 0 {
                self.span_close_chunk(renderer, run.binding, compiler, scratch);
                if compiler.aborted {
                    return;
                }
                continue;
            }
            if renderer.run_store.staging_has_arcs() && renderer.run_store.mode().trig_fill {
                compiler.aborted = true;
                return;
            }
            from += taken;
        }
    }

    #[cold]
    fn span_text_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (text, geometry): (&'s crate::scene::TextDraw, (Rect, f32)),
        run: &SegmentRun<'s, '_>,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        debug_assert!(run.slot.is_none(), "retained spans have no atlas slot");
        let glyph_start = scratch.glyph_cmds.len();
        let instance_start = scratch.glyph_instances.plain.len();
        let viewport = self.text_viewport(renderer, run);
        let mut parts = renderer.draw_parts();
        let drew_glyphs = parts.text.append_retained_text_glyph_draws(
            (text, geometry),
            viewport,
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
                        return Ok(());
                    }
                    GlyphLane::Flush => {
                        scratch.glyph_instances.park(&mut scratch.glyph_cmds, at);
                        self.span_draw_held(renderer, run.binding, compiler, scratch);
                        if compiler.aborted {
                            return Ok(());
                        }
                        held = scratch.glyph_instances.unpark(&mut scratch.glyph_cmds);
                    }
                }
                let cmds = &scratch.glyph_cmds[held.clone()];
                compiler
                    .held
                    .hold(held, cmds.iter().map(crate::render::GlyphDrawCmd::bounds));
            }
            return Ok(());
        }
        compiler.aborted = true;
        Ok(())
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
        let paint_start = self.arena_draws.len();
        renderer.cut_arena(open, &mut self.arena_draws);
        let end = self.arena_draws.len();
        self.mesh_arena(renderer, binding, paint_start..end);
        if end > paint_start {
            let uniform_slot = self.chunk_uniform_slot(renderer, binding);
            let subchunk = compiler.subchunks.len();
            let rel_paint = (paint_start - self.chunk_start)..(end - self.chunk_start);
            compiler.steps.push(RetainedStep::Shapes {
                subchunk,
                paint: rel_paint,
                interiors: None,
                clip: self.chunk_clip,
                rel_depth: self.chunk_base.saturating_sub(compiler.mark.depth_seq),
            });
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
        if compiler.check_pipelines {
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
                renderer.run_store.discard_open_arena(open);
                compiler.aborted = true;
                return;
            }
        }
        let subchunk_draws = self.arena_draws[self.chunk_start..end].to_vec();
        let Some(subchunk) = renderer.finish_retained_subchunk(open, subchunk_draws) else {
            return;
        };
        let subchunk_index = compiler.subchunks.len();
        compiler.subchunks.push(subchunk);
        let uniform_slot = self.chunk_uniform_slot(renderer, binding);
        let rel_depth = self.chunk_base.saturating_sub(compiler.mark.depth_seq);
        if self.depth.is_on() {
            self.depth_seq = self.depth_seq.saturating_add(records);
        }
        compiler.steps.push(RetainedStep::Shapes {
            subchunk: subchunk_index,
            paint: (paint_start - self.chunk_start)..total_draws,
            interiors: Some(0..total_draws),
            clip: self.chunk_clip,
            rel_depth,
        });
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
        let Some(open) = self.chunk else {
            self.span_flush(renderer, binding, compiler, scratch);
            return;
        };
        self.span_cut_paint(renderer, binding, open, compiler, scratch);
        let base = self.depth_seq.saturating_add(renderer.open_arena_records());
        let held = compiler.held.take();
        let behind = held.behind;
        if let Some(cmds) = held.glyphs {
            self.span_push_glyphs(renderer, binding, cmds, Some(base), compiler, scratch);
            if compiler.aborted {
                return;
            }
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
        for held in runs.drain(..) {
            let (snapped, window) = FirstRun::split(held.window);
            if let Some(color) = snapped {
                self.span_append_run(renderer, (held.draw, 0..1), &held.run, (compiler, scratch));
                if compiler.aborted {
                    break;
                }
                renderer.run_store.recolor_last_arena_body(color);
            }
            if held.draw.record_count() > window.start {
                self.span_append_run(
                    renderer,
                    (held.draw, window),
                    &held.run,
                    (compiler, scratch),
                );
                if compiler.aborted {
                    break;
                }
            }
        }
        self.held_runs = runs;
        if compiler.aborted {
            return;
        }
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
            if compiler.aborted {
                return;
            }
        }
        let held = compiler.held.take();
        let behind = held.behind;
        let glyphs = held
            .glyphs
            .map(|cmds| self.span_collect_glyphs(cmds, compiler, scratch));
        if compiler.aborted {
            return;
        }
        self.span_close_chunk(renderer, binding, compiler, scratch);
        if compiler.aborted {
            return;
        }
        if let Some(draws) = glyphs
            && !draws.is_empty()
        {
            self.span_emit_glyphs(renderer, binding, draws, None, compiler, scratch);
        }
        if behind {
            self.span_draw_behind(renderer, binding, compiler, scratch);
            if compiler.aborted {
                return;
            }
            self.span_close_chunk(renderer, binding, compiler, scratch);
        }
    }

    #[cold]
    fn span_collect_glyphs(
        &self,
        cmds: Range<usize>,
        compiler: &mut SpanCompiler,
        scratch: &PassScratch,
    ) -> Range<usize> {
        let all_plain = scratch.glyph_cmds[cmds.clone()]
            .iter()
            .all(crate::render::GlyphDrawCmd::takes_shared_plain);
        if !all_plain {
            compiler.aborted = true;
            return 0..0;
        }
        let draw_start = compiler.glyph_draws.len();
        let plain_base =
            u32::try_from(compiler.mark.plain_glyphs).expect("plain glyph base fits u32");
        for draw in GlyphDraws::new(&scratch.glyph_cmds[cmds]) {
            if let GlyphDrawStep::Shared(
                instances,
                quads @ (GlyphQuads::Plain | GlyphQuads::Aligned),
            ) = draw.step
            {
                if compiler.check_pipelines
                    && !match quads {
                        GlyphQuads::Plain => compiler.plain_glyph_ready,
                        GlyphQuads::Aligned => compiler.aligned_glyph_ready,
                        GlyphQuads::Turned => false,
                    }
                {
                    compiler.aborted = true;
                    return 0..0;
                }
                compiler.glyph_draws.push(RetainedGlyphDraw {
                    atlas: std::rc::Rc::clone(draw.atlas),
                    instances: (instances.start - plain_base)..(instances.end - plain_base),
                    quads,
                    scissor: draw.scissor,
                });
            }
        }
        draw_start..compiler.glyph_draws.len()
    }

    #[cold]
    fn span_emit_glyphs(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        draws: Range<usize>,
        base: Option<u32>,
        compiler: &mut SpanCompiler,
        scratch: &mut PassScratch,
    ) {
        let place = if self.depth.is_on() {
            base.unwrap_or_else(|| self.next_place())
        } else {
            0
        };
        let uniform_slot = self.retained_slot(renderer, binding, place);
        let rel_depth = if self.depth.is_on() {
            place.saturating_sub(compiler.mark.depth_seq)
        } else {
            0
        };
        compiler.steps.push(RetainedStep::Glyphs {
            draws: draws.clone(),
            rel_depth,
        });
        let idx =
            u32::try_from(scratch.retained_glyphs.len()).expect("retained glyph batches fit u32");
        scratch.retained_glyphs.push(RetainedGlyphsBatch {
            source: RetainedSource::Pending(compiler.pending_index),
            draws,
            uniform_slot,
            scissor: binding.scissor,
        });
        self.batches.push(Batch::RetainedGlyphs(idx));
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
        let draws = self.span_collect_glyphs(cmds, compiler, scratch);
        if compiler.aborted || draws.is_empty() {
            return;
        }
        self.span_emit_glyphs(renderer, binding, draws, base, compiler, scratch);
    }
}
