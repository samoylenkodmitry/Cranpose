use std::{cell::Cell, ops::Range};

use cranpose_ui_graphics::{FRAGMENT_KIND_ARC, RecordLane};

use super::span_held::SpanHeldDraws;
use crate::{
    draw_pass::{Batch, PassScratch, PassSegment, SegmentRun},
    render::{
        GlyphDrawStep, GlyphDraws, GlyphQuads, GpuRenderer, PassDepth, RunTier, SegmentClip,
        ShapePipelineKey, clip_scissor,
    },
    retained_pass::{
        RetainedChunk, RetainedChunkKey, RetainedGlyphDraw, RetainedSpan, RetainedStep,
    },
    run_store::retained::StagedArenaSubchunk,
    scene::{DrawOp, DrawOpKind, RunDraw, SolidFillDraw},
};

pub(super) fn moving_span_has_internal_clip(span: &RetainedSpan, compiler: &SpanCompiler) -> bool {
    span.compiled_origin_px.is_some()
        && (compiler
            .glyph_draws
            .iter()
            .any(|draw| draw.scissor.is_some())
            || compiler
                .steps
                .iter()
                .any(|step| matches!(step, RetainedStep::Shapes { clip: Some(_), .. })))
}

pub(super) fn locate_span_in_segment(
    segment: &PassSegment<'_>,
    span: &RetainedSpan,
    op_cursor: usize,
    comp_cursor: usize,
) -> Option<(usize, usize, usize)> {
    let first_op = segment.scene.draw_ops().get(span.op_start)?;
    let last_op = segment
        .scene
        .draw_ops()
        .get(span.op_end.saturating_sub(1))?;
    let (z_start, z_end) = (first_op.z_index(), last_op.z_index());
    let ops = segment.ops;
    let start = op_cursor + ops[op_cursor..].partition_point(|op| op.z_index() < z_start);
    if start >= ops.len() || ops[start].z_index() != z_start {
        return None;
    }
    let end = start + (span.op_end - span.op_start);
    if end > ops.len() || ops[end - 1].z_index() != z_end {
        return None;
    }
    if start == 0 && segment.first_run_window.is_some() {
        return None;
    }
    let composites = segment.composites;
    let comp_before =
        comp_cursor + composites[comp_cursor..].partition_point(|c| c.z_index < z_start);
    if composites
        .get(comp_before)
        .is_some_and(|c| c.z_index <= z_end)
    {
        return None;
    }
    Some((start, end, comp_before))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FirstOpReadiness {
    Ready,
    WaitingPipelines,
    Ineligible,
}

fn first_run_ready(
    renderer: &GpuRenderer,
    draw: &RunDraw,
    run: &SegmentRun<'_, '_>,
    depth: PassDepth,
    clip_scissor: &mut clip_scissor::Last,
) -> FirstOpReadiness {
    let trig_fill = renderer.run_store.mode().trig_fill.is_some();
    let check_pipelines = renderer.retained_defers_pipelines();
    if renderer.run_is_stored(draw) {
        return FirstOpReadiness::Ineligible;
    }
    if !check_pipelines && !trig_fill {
        return FirstOpReadiness::Ready;
    }
    let placement = &draw.placement;
    let paint_clip = clip_scissor.arena(placement, run.segment.scale, &run.viewport);
    let segment_clip = SegmentClip::of(placement, paint_clip.is_some());
    let ablation = renderer.ablation.shape;
    let shapes = &renderer.pipelines.shape_pipelines;
    for segment in draw.segment_records() {
        if segment.lane != RecordLane::Shapes {
            continue;
        }
        if trig_fill && segment.kinds & (1 << FRAGMENT_KIND_ARC) != 0 {
            return FirstOpReadiness::Ineligible;
        }
        if !check_pipelines {
            continue;
        }
        let key = ShapePipelineKey::of_run(
            segment,
            placement,
            RunTier::Arena,
            ablation,
            run.turns,
            (depth, segment_clip),
            run.snap,
        );
        if !shapes.is_exact_ready(key) {
            return FirstOpReadiness::WaitingPipelines;
        }
        if depth.is_on()
            && segment.occluders
            && key
                .interior()
                .is_some_and(|interior| !shapes.is_exact_ready(interior))
        {
            return FirstOpReadiness::WaitingPipelines;
        }
    }
    FirstOpReadiness::Ready
}

fn first_solid_ready(
    renderer: &GpuRenderer,
    fill: &SolidFillDraw,
    run: &SegmentRun<'_, '_>,
    depth: PassDepth,
    clip_scissor: &mut clip_scissor::Last,
) -> FirstOpReadiness {
    if !renderer.retained_defers_pipelines() {
        return FirstOpReadiness::Ready;
    }
    let placement = &fill.placement;
    let paint_clip = clip_scissor.arena(placement, run.segment.scale, &run.viewport);
    let segment_clip = SegmentClip::of(placement, paint_clip.is_some());
    let shapes = &renderer.pipelines.shape_pipelines;
    let key =
        ShapePipelineKey::of_solid_fill(renderer.ablation.shape, run.turns, (depth, segment_clip));
    if !shapes.is_exact_ready(key) {
        return FirstOpReadiness::WaitingPipelines;
    }
    if depth.is_on()
        && fill.occludes()
        && key
            .interior()
            .is_some_and(|interior| !shapes.is_exact_ready(interior))
    {
        return FirstOpReadiness::WaitingPipelines;
    }
    FirstOpReadiness::Ready
}

// Cheap O(1) check on a span's first op before flushing the open frame arena,
// so unready spans fall back to the plain arena without splitting batches.
pub(super) fn first_op_ready(
    renderer: &GpuRenderer,
    first: DrawOp,
    run: &SegmentRun<'_, '_>,
    depth: PassDepth,
    clip_scissor: &mut clip_scissor::Last,
) -> FirstOpReadiness {
    match first.kind() {
        DrawOpKind::Run(index) => first_run_ready(
            renderer,
            run.segment.scene.run(index),
            run,
            depth,
            clip_scissor,
        ),
        DrawOpKind::SolidFill(index) => first_solid_ready(
            renderer,
            run.segment.scene.solid_fill(index),
            run,
            depth,
            clip_scissor,
        ),
        DrawOpKind::Text(index) => {
            let text = run.segment.scene.text(index);
            if !text.static_motion() || text.has_gradient() {
                return FirstOpReadiness::Ineligible;
            }
            if !renderer.retained_defers_pipelines()
                || renderer.retained_glyph_quads_ready(depth, GlyphQuads::Plain)
                || renderer.retained_glyph_quads_ready(depth, GlyphQuads::Aligned)
            {
                FirstOpReadiness::Ready
            } else {
                FirstOpReadiness::WaitingPipelines
            }
        }
        _ => FirstOpReadiness::Ineligible,
    }
}

// A newly compiled retained chunk awaiting staging into `FrameCacheTxn`
// once `encode_pass` confirms its own draws ran without stand-ins or fallbacks.
pub(in crate::draw_pass) struct PendingRetained {
    pub(in crate::draw_pass) key: RetainedChunkKey,
    pub(in crate::draw_pass) chunk: RetainedChunk,
    pub(in crate::draw_pass) cacheable: bool,
    pub(in crate::draw_pass) drew_stand_in: Cell<bool>,
}

// CPU-staged subchunk awaiting whole-span validation before either uploading
// to immutable retained GPU buffers or demoting into the ordinary frame arena.
pub(super) struct StagedSubchunk {
    pub(super) arena: StagedArenaSubchunk,
    pub(super) draws_range: Range<usize>,
}

// Glyph commands collected during span compilation: retained while the span
// stays eligible, or ordinary `Batch::Glyphs` once rejected.
pub(super) enum SpanGlyphs {
    Retained {
        draws: Range<usize>,
        cmds: Range<usize>,
    },
    Ordinary(Range<usize>),
}

// PassPrep and PassScratch lengths recorded at span start so batches can be
// demoted in place to ordinary draws on rejection or finalized on success.
#[derive(Clone, Copy)]
pub(super) struct SpanMark {
    pub(super) batches: usize,
    pub(super) retained_shapes: usize,
    pub(super) retained_glyphs: usize,
    pub(super) plain_glyphs: usize,
    pub(super) glyph_cmds: usize,
    pub(super) depth_seq: u32,
}

pub(super) struct SpanCompiler {
    pub(super) pending_index: usize,
    pub(super) mark: SpanMark,
    pub(super) atlas_gen_before: u64,
    pub(super) check_pipelines: bool,
    pub(super) trig_fill: bool,
    pub(super) plain_glyph_ready: bool,
    pub(super) aligned_glyph_ready: bool,
    pub(super) staged_subchunks: Vec<StagedSubchunk>,
    pub(super) steps: Vec<RetainedStep>,
    pub(super) glyph_draws: Vec<RetainedGlyphDraw>,
    pub(super) rejected: bool,
    pub(super) held: Box<SpanHeldDraws>,
}

impl SpanCompiler {
    pub(super) fn start(
        renderer: &GpuRenderer,
        depth: PassDepth,
        mark: SpanMark,
        scratch: &mut PassScratch,
    ) -> Self {
        scratch.span_held_used = true;
        let mut held = scratch.span_held.take().unwrap_or_default();
        held.clear();
        let check_pipelines = renderer.retained_defers_pipelines();
        let plain_glyph_ready =
            !check_pipelines || renderer.retained_glyph_quads_ready(depth, GlyphQuads::Plain);
        let aligned_glyph_ready =
            plain_glyph_ready || renderer.retained_glyph_quads_ready(depth, GlyphQuads::Aligned);
        Self {
            pending_index: scratch.pending_retained.len(),
            mark,
            atlas_gen_before: renderer.glyph_atlas_generation(),
            check_pipelines,
            trig_fill: renderer.run_store.mode().trig_fill.is_some(),
            plain_glyph_ready,
            aligned_glyph_ready,
            staged_subchunks: Vec::new(),
            steps: Vec::new(),
            glyph_draws: Vec::new(),
            rejected: false,
            held,
        }
    }
}

// Rewrites provisional retained batches produced since `mark` into ordinary
// `Batch::Arena` and `Batch::Glyphs` draws in place, preserving exact paint
// order and depth slots without re-preparing earlier ops.
#[cold]
pub(super) fn demote_span_batches(
    batches: &mut [Batch],
    scratch: &mut PassScratch,
    mark: SpanMark,
    arena_chunks: &[usize],
) {
    for batch in &mut batches[mark.batches..] {
        match *batch {
            Batch::RetainedShapes(index) => {
                let retained = &scratch.retained_shapes[index as usize];
                *batch = Batch::Arena {
                    chunk: arena_chunks[retained.subchunk],
                    uniform_slot: retained.uniform_slot,
                    paint: retained.draws.clone(),
                    interiors: retained.interiors.clone(),
                    scissor: retained.scissor,
                    clip: retained.clip,
                };
            }
            Batch::RetainedGlyphs(index) => {
                let retained = &scratch.retained_glyphs[index as usize];
                *batch = Batch::Glyphs {
                    cmds: retained.cmds.clone(),
                    uniform_slot: retained.uniform_slot,
                    scissor: retained.scissor,
                };
            }
            _ => {}
        }
    }
    scratch.retained_shapes.truncate(mark.retained_shapes);
    scratch.retained_glyphs.truncate(mark.retained_glyphs);
}

#[cold]
pub(super) fn collect_span_glyphs(
    cmds: Range<usize>,
    compiler: &mut SpanCompiler,
    scratch: &PassScratch,
) -> SpanGlyphs {
    if compiler.rejected {
        return SpanGlyphs::Ordinary(cmds);
    }
    let all_plain = scratch.glyph_cmds[cmds.clone()]
        .iter()
        .all(crate::render::GlyphDrawCmd::takes_shared_plain);
    if !all_plain {
        compiler.rejected = true;
        return SpanGlyphs::Ordinary(cmds);
    }
    let draw_start = compiler.glyph_draws.len();
    let plain_base = u32::try_from(compiler.mark.plain_glyphs).expect("plain glyph base fits u32");
    for draw in GlyphDraws::new(&scratch.glyph_cmds[cmds.clone()]) {
        if let GlyphDrawStep::Shared(instances, quads @ (GlyphQuads::Plain | GlyphQuads::Aligned)) =
            draw.step
        {
            if compiler.check_pipelines
                && !match quads {
                    GlyphQuads::Plain => compiler.plain_glyph_ready,
                    GlyphQuads::Aligned => compiler.aligned_glyph_ready,
                    GlyphQuads::Turned => false,
                }
            {
                compiler.glyph_draws.truncate(draw_start);
                compiler.rejected = true;
                return SpanGlyphs::Ordinary(cmds);
            }
            compiler.glyph_draws.push(RetainedGlyphDraw {
                atlas: std::rc::Rc::clone(draw.atlas),
                instances: (instances.start - plain_base)..(instances.end - plain_base),
                quads,
                scissor: draw.scissor,
            });
        }
    }
    SpanGlyphs::Retained {
        draws: draw_start..compiler.glyph_draws.len(),
        cmds,
    }
}
