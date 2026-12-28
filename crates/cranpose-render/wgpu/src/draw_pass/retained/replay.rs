// Replaying cached retained flat-subtree chunks inside `PassPrep`.

use smallvec::SmallVec;

use crate::{
    draw_pass::{
        Batch, PassPrep, PassScratch, SegmentBinding, SegmentRun,
        batch::{RetainedGlyphsBatch, RetainedShapesBatch, RetainedSource},
    },
    frame_graph::FrameCommandRecorder,
    render::{GpuRenderer, ViewportUniformParams},
    retained_pass::{RetainedChunkKey, RetainedChunkRef, RetainedStep},
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "retained replay lives in its own submodule"
)]
impl<'s, C: FrameCommandRecorder> PassPrep<'_, 's, C> {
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
    pub(in crate::draw_pass) fn replay_retained_chunk(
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
        let Some(replay_scissor) =
            crate::scissor::intersect_scissors(run.binding.scissor, chunk_ref.replay_clip)
        else {
            return Ok(());
        };
        let delta_px = [
            chunk_ref.replay_origin_px[0] - chunk.compiled_origin_px[0],
            chunk_ref.replay_origin_px[1] - chunk.compiled_origin_px[1],
        ];
        let shifted = delta_px != [0.0, 0.0];
        let (depth_span, glyph_pixels) = (chunk.depth_span, chunk.glyph_pixels);
        let (subchunk_count, step_count) = (chunk.subchunks.len(), chunk.steps.len());
        if crate::gpu_stats::gpu_stats_enabled() && glyph_pixels > 0.0 {
            renderer.frame_stats.add_glyph_pixels(glyph_pixels);
        }
        self.flush(renderer, run.binding, scratch);
        let mut replay_binding = run.binding;
        replay_binding.scissor = replay_scissor;
        if shifted {
            replay_binding.bound.offset = [
                replay_binding.bound.offset[0] - delta_px[0],
                replay_binding.bound.offset[1] - delta_px[1],
            ];
            if !self.depth.is_on() {
                replay_binding.uniform_slot = renderer
                    .viewport_uniforms
                    .claim_viewport(&renderer.pipelines, replay_binding.bound);
            }
        }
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
                (chunk_ref.key, replay_binding, base_depth),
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

    pub(super) fn retained_slot(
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
}
