use std::{
    ops::Range,
    sync::atomic::{AtomicUsize, Ordering},
};

use cranpose_ui_graphics::{Rect, ShapeRecordBody, ShapeRecordCurve};

use super::{
    Batch, PassPrep, PassScratch, SegmentRun,
    held_draws::LaneCells,
    op_items::{Texts, visible_solid_fill_bounds},
    overlay_batches::GlyphBatchPlace,
    shape_reach::plain_solid_reach,
};
use crate::{
    frame_graph::FrameCommandRecorder,
    render::{
        GLYPH_TABLE_SLOTS_WORDS, GlyphDrawCmd, GlyphInstance, GlyphQuads, GpuRenderer, PassDepth,
        PlainChunksMark, SegmentClip, ShapePipelineKey, TargetRect, ViewportUniformParams,
        glyph_snapshot::{GlyphTableSnapshot, SnapshotTextOutcome},
        text_draw_geometry_in_rect,
    },
    run_store::{PlacementData, SolidBatchPaint, SolidSlice},
    scene::{DrawOp, DrawOpKind},
    scenes::{DrawIndex, SceneView},
    scissor::{target_rect_union, target_rects_overlap},
    shape_pipelines::DemandedPaint,
};

const SERIAL_PREFIX_OPS: usize = 256;
const PIECE_OPS: usize = 4_096;
const MIN_OPS_PER_THREAD: usize = 8_192;
const MAX_THREADS: usize = 6;
// One draw in this many may come back from the workers: each breaks the draws
// around it apart, where the pass on one thread holds them back and joins them.
const OPS_PER_GIVEN_BACK: usize = 32;
pub(super) const MIN_PARALLEL_OPS: usize = SERIAL_PREFIX_OPS + MIN_OPS_PER_THREAD * 2;

#[derive(Clone, Copy)]
pub(super) struct ParallelPlainOpsPlan {
    threads: usize,
    solid_key: ShapePipelineKey,
}

#[derive(Clone, Copy)]
struct PieceGlyphCmd {
    quad_start: usize,
    quad_end: usize,
    quads: GlyphQuads,
    bounds: TargetRect,
}

enum PieceStep {
    SubPass {
        solids: Range<usize>,
        occluders: bool,
        shape_union: Option<TargetRect>,
        glyphs: Range<usize>,
        glyph_union: Option<TargetRect>,
    },
    Fallback(usize),
}

struct PieceSpan {
    worker: usize,
    quads: Range<usize>,
    steps: Range<usize>,
    glyph_runs: u32,
    glyph_hits: u32,
}

// Per-worker buffers pre-allocated on the calling thread before spawning
// scoped workers, so worker threads perform zero heap allocations (preventing
// per-thread allocator arenas from retaining resident RSS after join). They
// hold `most_pieces` pieces of a scene of short texts without growing.
struct WorkerArena {
    bodies: Vec<ShapeRecordBody>,
    curves: Vec<ShapeRecordCurve>,
    quads: Vec<GlyphInstance>,
    glyph_cmds: Vec<PieceGlyphCmd>,
    steps: Vec<PieceStep>,
    held_cells: LaneCells,
    produced: Vec<(usize, PieceSpan)>,
    used_slots: [u64; GLYPH_TABLE_SLOTS_WORDS],
}

impl WorkerArena {
    fn preallocated(most_pieces: usize, draw_texts: Texts) -> Self {
        let ops_est = most_pieces * PIECE_OPS;
        let solid_cap = ops_est / 2;
        let quad_cap = if draw_texts == Texts::Drawn {
            ops_est * 2
        } else {
            0
        };
        Self {
            bodies: Vec::with_capacity(solid_cap),
            curves: Vec::with_capacity(solid_cap),
            quads: Vec::with_capacity(quad_cap),
            glyph_cmds: Vec::with_capacity(most_pieces * 4),
            steps: Vec::with_capacity(most_pieces * 4),
            held_cells: LaneCells::default(),
            produced: Vec::with_capacity(most_pieces),
            used_slots: [0u64; GLYPH_TABLE_SLOTS_WORDS],
        }
    }
}

struct CompiledWorkers {
    arenas: Vec<WorkerArena>,
    ordered: Vec<Option<PieceSpan>>,
    used_slots: [u64; GLYPH_TABLE_SLOTS_WORDS],
    total_solids: usize,
}

#[derive(Clone, Copy)]
struct WorkerShared<'s> {
    scene: SceneView<'s>,
    ops: &'s [DrawOp],
    tail_start: usize,
    tail_end: usize,
    scale: f32,
    viewport: ViewportUniformParams,
    viewport_rect: Rect,
    draw_texts: Texts,
    snapshot: GlyphTableSnapshot<'s>,
    given_back: &'s GivenBack,
}

// How many draws the workers gave back, and how many they may.
struct GivenBack {
    count: AtomicUsize,
    most: usize,
}

impl GivenBack {
    fn among(ops: usize) -> Self {
        Self {
            count: AtomicUsize::new(0),
            most: ops / OPS_PER_GIVEN_BACK,
        }
    }

    fn is_too_many(&self) -> bool {
        self.count.load(Ordering::Relaxed) > self.most
    }
}

struct PassRollbackMark {
    batches: usize,
    arena_draws: usize,
    glyph_cmds: usize,
    plain_quads: usize,
    plain_chunks: Option<PlainChunksMark>,
    image_vertices: usize,
    image_indices: usize,
    image_clips: usize,
    image_cmds: usize,
    mesh_ranges: usize,
    depth_seq: u32,
    overlay_glyphs: Option<GlyphBatchPlace>,
    overlay_images: Option<ViewportUniformParams>,
    remaining_shape_records: usize,
}

struct OpenSubPass {
    solid_start: usize,
    occluders: bool,
    shape_union: Option<TargetRect>,
    glyph_cmd_start: usize,
    glyph_union: Option<TargetRect>,
}

impl OpenSubPass {
    fn new(arena: &WorkerArena) -> Self {
        Self {
            solid_start: arena.bodies.len(),
            occluders: false,
            shape_union: None,
            glyph_cmd_start: arena.glyph_cmds.len(),
            glyph_union: None,
        }
    }

    // Leaves the draw op at `op_index` to the calling thread, after all before it.
    fn give_back(&mut self, shared: WorkerShared<'_>, op_index: usize, arena: &mut WorkerArena) {
        self.flush_into(arena);
        arena.steps.push(PieceStep::Fallback(op_index));
        shared.given_back.count.fetch_add(1, Ordering::Relaxed);
    }

    #[inline(never)]
    fn flush_into(&mut self, arena: &mut WorkerArena) {
        let solid_end = arena.bodies.len();
        let glyph_end = arena.glyph_cmds.len();
        if solid_end == self.solid_start && glyph_end == self.glyph_cmd_start {
            return;
        }
        arena.steps.push(PieceStep::SubPass {
            solids: self.solid_start..solid_end,
            occluders: std::mem::take(&mut self.occluders),
            shape_union: self.shape_union.take(),
            glyphs: self.glyph_cmd_start..glyph_end,
            glyph_union: self.glyph_union.take(),
        });
        self.solid_start = solid_end;
        self.glyph_cmd_start = glyph_end;
        arena.held_cells.clear();
    }

    fn push_glyph(
        &mut self,
        arena: &mut WorkerArena,
        quad_range: Range<usize>,
        quads: GlyphQuads,
        bounds: TargetRect,
    ) {
        if arena.glyph_cmds.len() > self.glyph_cmd_start
            && let Some(last) = arena.glyph_cmds.last_mut()
            && last.quad_end == quad_range.start
            && last.quads == quads
        {
            last.quad_end = quad_range.end;
            last.bounds = target_rect_union(last.bounds, bounds);
        } else {
            arena.glyph_cmds.push(PieceGlyphCmd {
                quad_start: quad_range.start,
                quad_end: quad_range.end,
                quads,
                bounds,
            });
        }
        self.glyph_union = Some(
            self.glyph_union
                .map_or(bounds, |union| target_rect_union(union, bounds)),
        );
    }
}

fn compile_solid_op(
    shared: WorkerShared<'_>,
    op_index: usize,
    solid_index: DrawIndex,
    open: &mut OpenSubPass,
    arena: &mut WorkerArena,
) {
    let fill = shared.scene.solid_fill(solid_index);
    if visible_solid_fill_bounds(fill, shared.viewport_rect, shared.scale).is_none() {
        return;
    }
    if !fill.placement.is_plain_unclipped() {
        open.give_back(shared, op_index, arena);
        return;
    }
    let reach = plain_solid_reach(
        fill.bounds(),
        fill.placement.offset,
        shared.scale,
        &shared.viewport,
    );
    if !arena.held_cells.is_empty() && reach.is_some_and(|rect| arena.held_cells.overlaps(rect)) {
        open.flush_into(arena);
    }
    let (mut body, curve) = fill.gpu_shape();
    body.rect[0] += fill.placement.offset.x;
    body.rect[1] += fill.placement.offset.y;
    body.placement = 0;
    arena.bodies.push(body);
    arena.curves.push(curve);
    open.occluders |= fill.occludes();
    if let Some(rect) = reach {
        open.shape_union = Some(
            open.shape_union
                .map_or(rect, |union| target_rect_union(union, rect)),
        );
    }
}

fn compile_text_op(
    shared: WorkerShared<'_>,
    (op_index, text_index, piece_quad_origin): (usize, DrawIndex, usize),
    open: &mut OpenSubPass,
    arena: &mut WorkerArena,
    stats: &mut (u32, u32),
) {
    if shared.draw_texts != Texts::Drawn {
        return;
    }
    let text = shared.scene.text(text_index);
    let Some(logical) = text_draw_geometry_in_rect(text, shared.viewport_rect, shared.scale) else {
        return;
    };
    match shared.snapshot.write_plain_text(
        (text, logical),
        (shared.viewport, shared.scale),
        &mut arena.quads,
        &mut arena.used_slots,
    ) {
        SnapshotTextOutcome::Empty => {}
        SnapshotTextOutcome::Fallback => {
            open.give_back(shared, op_index, arena);
        }
        SnapshotTextOutcome::Drawn(drawn) => {
            let quad_end = arena.quads.len() - piece_quad_origin;
            let quad_start = quad_end - drawn.written;
            open.push_glyph(arena, quad_start..quad_end, drawn.quads, drawn.bounds);
            arena.held_cells.mark(drawn.bounds);
            stats.0 = stats.0.saturating_add(1);
            stats.1 = stats
                .1
                .saturating_add(u32::try_from(drawn.written).unwrap_or(u32::MAX));
        }
    }
}

fn compile_piece(
    shared: WorkerShared<'_>,
    worker_index: usize,
    piece_index: usize,
    arena: &mut WorkerArena,
) -> PieceSpan {
    let start = shared.tail_start + piece_index * PIECE_OPS;
    let end = (start + PIECE_OPS).min(shared.tail_end);
    let quad_start = arena.quads.len();
    let step_start = arena.steps.len();
    let mut open = OpenSubPass::new(arena);
    arena.held_cells.clear();
    let mut glyph_stats = (0u32, 0u32);

    for op_index in start..end {
        match shared.ops[op_index].kind() {
            DrawOpKind::SolidFill(index) => {
                compile_solid_op(shared, op_index, index, &mut open, arena);
            }
            DrawOpKind::Text(index) => {
                compile_text_op(
                    shared,
                    (op_index, index, quad_start),
                    &mut open,
                    arena,
                    &mut glyph_stats,
                );
            }
            DrawOpKind::Run(_) | DrawOpKind::RetainedChunk(_) => {
                open.give_back(shared, op_index, arena);
            }
            DrawOpKind::Image(_) | DrawOpKind::Shadow(_) | DrawOpKind::RRectShadow(_) => {
                debug_assert!(false, "plain_ops draws no image and no shadow");
            }
        }
    }
    open.flush_into(arena);
    PieceSpan {
        worker: worker_index,
        quads: quad_start..arena.quads.len(),
        steps: step_start..arena.steps.len(),
        glyph_runs: glyph_stats.0,
        glyph_hits: glyph_stats.1,
    }
}

#[inline(never)]
fn run_worker_loop(
    shared: WorkerShared<'_>,
    worker_index: usize,
    (num_pieces, most_pieces): (usize, usize),
    next_piece: &AtomicUsize,
    arena: &mut WorkerArena,
) {
    for _ in 0..most_pieces {
        let piece_index = next_piece.fetch_add(1, Ordering::Relaxed);
        if piece_index >= num_pieces || shared.given_back.is_too_many() {
            break;
        }
        let span = compile_piece(shared, worker_index, piece_index, arena);
        arena.produced.push((piece_index, span));
    }
}

#[cold]
#[inline(never)]
fn run_pieces_in_parallel(
    shared: WorkerShared<'_>,
    num_pieces: usize,
    threads: usize,
) -> CompiledWorkers {
    // A worker faster than the others takes up to half its share more.
    let share = num_pieces.div_ceil(threads);
    let most_pieces = share + share.div_ceil(2);
    let mut arenas: Vec<WorkerArena> = (0..threads)
        .map(|_| WorkerArena::preallocated(most_pieces, shared.draw_texts))
        .collect();
    let next_piece = AtomicUsize::new(0);
    let pieces = (num_pieces, most_pieces);

    std::thread::scope(|scope| {
        let (first, rest) = arenas.split_first_mut().expect("threads >= 2");
        for (offset, arena) in rest.iter_mut().enumerate() {
            let worker_index = offset + 1;
            let next_piece = &next_piece;
            scope.spawn(move || {
                run_worker_loop(shared, worker_index, pieces, next_piece, arena);
            });
        }
        run_worker_loop(shared, 0, pieces, &next_piece, first);
    });

    collect_compiled_workers(arenas, num_pieces)
}

#[cold]
#[inline(never)]
fn collect_compiled_workers(mut arenas: Vec<WorkerArena>, num_pieces: usize) -> CompiledWorkers {
    let mut ordered: Vec<Option<PieceSpan>> = (0..num_pieces).map(|_| None).collect();
    let mut used_slots = [0u64; GLYPH_TABLE_SLOTS_WORDS];
    let mut total_solids = 0usize;

    for arena in &mut arenas {
        for (dst, src) in used_slots.iter_mut().zip(&arena.used_slots) {
            *dst |= *src;
        }
        total_solids += arena.bodies.len();
        for (index, span) in arena.produced.drain(..) {
            ordered[index] = Some(span);
        }
    }

    CompiledWorkers {
        arenas,
        ordered,
        used_slots,
        total_solids,
    }
}

struct PendingMerge {
    solids: Vec<SolidSlice>,
    occluders: bool,
    glyph_cmds: Option<Range<usize>>,
    glyph_union: Option<TargetRect>,
    remaining_records: usize,
}

struct ParallelMergeState {
    pending: PendingMerge,
    solid_key: ShapePipelineKey,
    quad_buffer_base: usize,
    fallback_buffer: Option<usize>,
}

type SolidSlicePair<'a> = (&'a [ShapeRecordBody], &'a [ShapeRecordCurve]);

#[expect(
    clippy::multiple_inherent_impl,
    reason = "parallel plain_ops path lives in its own module"
)]
impl<'s, C: FrameCommandRecorder> PassPrep<'_, 's, C> {
    #[cold]
    #[inline(never)]
    pub(super) fn parallel_plain_ops_plan(
        &self,
        renderer: &GpuRenderer,
        range: &Range<usize>,
        run: &SegmentRun<'s, '_>,
    ) -> Option<ParallelPlainOpsPlan> {
        if renderer.ablation.parallel_plain_ops
            || !self.held.is_empty()
            || self.chunk.is_some()
            || run.slot.is_some()
            || !run.viewport.transform.is_identity()
            || ((run.shift[0].to_bits() | run.shift[1].to_bits()) & 0x7fff_ffff) != 0
            || renderer.run_store.tracks_fill_stats()
        {
            return None;
        }
        let remaining = range.len().saturating_sub(SERIAL_PREFIX_OPS);
        let max_by_work = remaining / MIN_OPS_PER_THREAD;
        if max_by_work < 2 {
            return None;
        }
        if !run.segment.scene.texts().is_empty() && !renderer.text.allows_parallel_plain_ops() {
            return None;
        }
        let available = std::thread::available_parallelism().map_or(1, usize::from);
        let threads = available.min(MAX_THREADS).min(max_by_work);
        if threads < 2 {
            return None;
        }
        let solid_key = ShapePipelineKey::of_solid_fill(
            renderer.ablation.shape,
            run.turns,
            (self.depth, SegmentClip::Untested),
        );
        if renderer
            .pipelines
            .awaits_solid_fill_stand_in(self.depth, solid_key)
        {
            return None;
        }
        Some(ParallelPlainOpsPlan { threads, solid_key })
    }

    fn rollback_mark(&self, scratch: &PassScratch) -> PassRollbackMark {
        PassRollbackMark {
            batches: self.batches.len(),
            arena_draws: self.arena_draws.len(),
            glyph_cmds: scratch.glyph_cmds.len(),
            plain_quads: scratch.glyph_instances.plain.len(),
            plain_chunks: scratch
                .glyph_instances
                .plain_chunks
                .as_deref()
                .map(crate::render::PlainGlyphChunks::mark),
            image_vertices: scratch.images.vertices.len(),
            image_indices: scratch.images.indices.len(),
            image_clips: scratch.images.clips.len(),
            image_cmds: scratch.images.cmds.len(),
            mesh_ranges: self.meshes.ranges.len(),
            depth_seq: self.depth_seq,
            overlay_glyphs: self.overlay_glyphs,
            overlay_images: self.overlay_images,
            remaining_shape_records: self.remaining_shape_records,
        }
    }

    #[cold]
    #[inline(never)]
    fn rollback_parallel_tail(
        &mut self,
        renderer: &mut GpuRenderer,
        scratch: &mut PassScratch,
        mark: &PassRollbackMark,
    ) {
        if let Some(open) = self.chunk.take() {
            renderer.run_store.discard_open_arena(open);
        }
        self.held.take();
        self.held_runs.clear();
        self.unpainted.clear();
        self.batches.truncate(mark.batches);
        self.arena_draws.truncate(mark.arena_draws);
        scratch.glyph_cmds.truncate(mark.glyph_cmds);
        scratch.glyph_instances.plain.truncate(mark.plain_quads);
        match mark.plain_chunks {
            Some(chunks_mark) => {
                if let Some(chunks) = scratch.glyph_instances.plain_chunks.as_deref_mut() {
                    chunks.truncate(chunks_mark);
                }
            }
            None => {
                scratch.glyph_instances.plain_chunks = None;
            }
        }
        scratch.images.vertices.truncate(mark.image_vertices);
        scratch.images.indices.truncate(mark.image_indices);
        scratch.images.clips.truncate(mark.image_clips);
        scratch.images.cmds.truncate(mark.image_cmds);
        self.meshes.ranges.truncate(mark.mesh_ranges);
        self.depth_seq = mark.depth_seq;
        self.overlay_glyphs = mark.overlay_glyphs;
        self.overlay_images = mark.overlay_images;
        self.remaining_shape_records = mark.remaining_shape_records;
    }

    #[cold]
    #[inline(never)]
    fn flush_pending_merge(
        &mut self,
        renderer: &mut GpuRenderer,
        run: &SegmentRun<'s, '_>,
        solids: &[SolidSlicePair<'_>],
        solid_key: ShapePipelineKey,
        pending: &mut PendingMerge,
        scratch: &mut PassScratch,
    ) {
        if !pending.solids.is_empty() {
            let draw_start = self.arena_draws.len();
            let (chunk, records) = renderer.run_store.place_solid_slices(
                &renderer.device,
                PlacementData::plain_zero(run.segment.scale, 0),
                solids,
                &pending.solids,
                &SolidBatchPaint {
                    key: solid_key,
                    occluders: pending.occluders,
                    record_hint: pending.remaining_records,
                },
                (&mut self.arena_draws, &mut self.pipelines),
            );
            let draw_end = self.arena_draws.len();
            if let Some(depth_keys) = self.depth_keys.as_mut() {
                depth_keys.add(DemandedPaint {
                    key: ShapePipelineKey::of_solid_fill(
                        renderer.ablation.shape,
                        run.turns,
                        (PassDepth::On, SegmentClip::Untested),
                    ),
                    occluders: pending.occluders,
                });
            }
            self.chunk_base = self.depth_seq;
            self.chunk_slot = None;
            let uniform_slot = self.chunk_uniform_slot(renderer, run.binding);
            if self.depth.is_on() {
                self.depth_seq = self.depth_seq.saturating_add(records);
            }
            self.overlay_glyphs = None;
            self.overlay_images = None;
            self.batches.push(Batch::Arena {
                chunk,
                uniform_slot,
                paint: draw_start..draw_end,
                interiors: Some(draw_start..draw_end),
                scissor: run.binding.scissor,
                clip: None,
            });
            pending.solids.clear();
            pending.occluders = false;
            pending.remaining_records = pending.remaining_records.saturating_sub(records as usize);
            self.remaining_shape_records = self
                .remaining_shape_records
                .saturating_sub(records as usize);
        }
        if let Some(cmds) = pending.glyph_cmds.take() {
            self.push_glyphs(renderer, run.binding, cmds, None, scratch);
        }
        pending.glyph_union = None;
    }

    #[cold]
    #[inline(never)]
    fn merge_piece_subpass(
        &mut self,
        (renderer, scratch): (&mut GpuRenderer, &mut PassScratch),
        (run, solids): (&SegmentRun<'s, '_>, &[SolidSlicePair<'_>]),
        state: &mut ParallelMergeState,
        (worker, piece_quad_base): (usize, usize),
        (solid_range, occluders, shape_union): (Range<usize>, bool, Option<TargetRect>),
        (glyphs, glyph_union): (&[PieceGlyphCmd], Option<TargetRect>),
    ) {
        if !solid_range.is_empty()
            && let Some(held_union) = state.pending.glyph_union
            && shape_union.is_none_or(|shape| target_rects_overlap(held_union, shape))
        {
            self.flush_pending_merge(
                renderer,
                run,
                solids,
                state.solid_key,
                &mut state.pending,
                scratch,
            );
        }
        if !solid_range.is_empty() {
            state.pending.solids.push(SolidSlice {
                worker,
                range: solid_range,
            });
            state.pending.occluders |= occluders;
        }
        if glyphs.is_empty() {
            return;
        }
        let atlas_bind = renderer
            .text
            .glyph_atlas_bind_group_ref(run.viewport.transform);
        let cmd_start = scratch.glyph_cmds.len();
        for cmd in glyphs {
            let range = (piece_quad_base + cmd.quad_start)..(piece_quad_base + cmd.quad_end);
            if let Some(pending_range) = &state.pending.glyph_cmds
                && scratch.glyph_cmds.len() > pending_range.start
                && scratch.glyph_cmds.last_mut().is_some_and(|last| {
                    last.try_merge_shared_range(
                        (range.clone(), cmd.quads),
                        None,
                        cmd.bounds,
                        atlas_bind,
                    )
                })
            {
                continue;
            }
            scratch.glyph_cmds.push(GlyphDrawCmd::shared(
                (range, cmd.quads),
                None,
                cmd.bounds,
                std::rc::Rc::clone(atlas_bind),
            ));
        }
        let cmd_end = scratch.glyph_cmds.len();
        state.pending.glyph_cmds = Some(match state.pending.glyph_cmds.take() {
            Some(prev) => prev.start..cmd_end,
            None => cmd_start..cmd_end,
        });
        if let Some(union) = glyph_union {
            state.pending.glyph_union = Some(
                state
                    .pending
                    .glyph_union
                    .map_or(union, |prev| target_rect_union(prev, union)),
            );
        }
    }

    #[cold]
    #[inline(never)]
    fn merge_piece_fallback(
        &mut self,
        (renderer, scratch): (&mut GpuRenderer, &mut PassScratch),
        (op_index, viewport_rect, run): (usize, Rect, &SegmentRun<'s, '_>),
        solids: &[SolidSlicePair<'_>],
        state: &mut ParallelMergeState,
        start_generation: u64,
    ) -> Result<AtlasStatus, String> {
        self.flush_pending_merge(
            renderer,
            run,
            solids,
            state.solid_key,
            &mut state.pending,
            scratch,
        );
        let fb_quad_start = scratch.glyph_instances.plain.len();
        let fb_cmd_start = scratch.glyph_cmds.len();
        self.plain_ops(
            (renderer, scratch),
            op_index..op_index + 1,
            viewport_rect,
            run,
        )?;
        self.flush(renderer, run.binding, scratch);
        if renderer.text.glyph_atlas_generation() != start_generation {
            return Ok(AtlasStatus::Changed);
        }
        if scratch.glyph_instances.plain.len() > fb_quad_start {
            let chunks = scratch.glyph_instances.plain_chunks.get_or_insert_default();
            let fb_buf = *state
                .fallback_buffer
                .get_or_insert_with(|| chunks.push_buffer(Vec::new()));
            let dst_base =
                chunks.append_to_buffer(fb_buf, &scratch.glyph_instances.plain[fb_quad_start..]);
            scratch.glyph_instances.plain.truncate(fb_quad_start);
            for cmd in &mut scratch.glyph_cmds[fb_cmd_start..] {
                cmd.move_quads(fb_quad_start, dst_base);
            }
        }
        Ok(AtlasStatus::Unchanged)
    }

    #[cold]
    #[inline(never)]
    fn merge_parallel_pieces(
        &mut self,
        (renderer, scratch): (&mut GpuRenderer, &mut PassScratch),
        (viewport_rect, run): (Rect, &SegmentRun<'s, '_>),
        compiled: &CompiledWorkers,
        state: &mut ParallelMergeState,
        start_generation: u64,
    ) -> Result<AtlasStatus, String> {
        let mut solid_views: [SolidSlicePair<'_>; MAX_THREADS] = [(&[], &[]); MAX_THREADS];
        for (dst, arena) in solid_views.iter_mut().zip(&compiled.arenas) {
            *dst = (&arena.bodies, &arena.curves);
        }
        let solids = &solid_views[..compiled.arenas.len()];
        for span in compiled.ordered.iter().flatten() {
            record_piece_stats(renderer, span.glyph_runs, span.glyph_hits);
            let piece_quad_base = scratch
                .glyph_instances
                .plain_chunks_mut()
                .push_slice(state.quad_buffer_base + span.worker, span.quads.clone());
            let arena = &compiled.arenas[span.worker];
            for step in &arena.steps[span.steps.clone()] {
                match step {
                    PieceStep::SubPass {
                        solids: solid_range,
                        occluders,
                        shape_union,
                        glyphs,
                        glyph_union,
                    } => self.merge_piece_subpass(
                        (renderer, scratch),
                        (run, solids),
                        state,
                        (span.worker, piece_quad_base),
                        (solid_range.clone(), *occluders, *shape_union),
                        (&arena.glyph_cmds[glyphs.clone()], *glyph_union),
                    ),
                    PieceStep::Fallback(op_index) => {
                        if self.merge_piece_fallback(
                            (renderer, scratch),
                            (*op_index, viewport_rect, run),
                            solids,
                            state,
                            start_generation,
                        )? == AtlasStatus::Changed
                        {
                            return Ok(AtlasStatus::Changed);
                        }
                    }
                }
            }
        }
        self.flush_pending_merge(
            renderer,
            run,
            solids,
            state.solid_key,
            &mut state.pending,
            scratch,
        );
        if renderer.text.glyph_atlas_generation() != start_generation {
            return Ok(AtlasStatus::Changed);
        }
        Ok(AtlasStatus::Unchanged)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn plain_ops_parallel(
        &mut self,
        (renderer, scratch): (&mut GpuRenderer, &mut PassScratch),
        plan: ParallelPlainOpsPlan,
        range: Range<usize>,
        viewport_rect: Rect,
        run: &SegmentRun<'s, '_>,
    ) -> Result<(), String> {
        let prefix_end = range.start + SERIAL_PREFIX_OPS;
        self.plain_ops(
            (renderer, scratch),
            range.start..prefix_end,
            viewport_rect,
            run,
        )?;
        self.flush(renderer, run.binding, scratch);
        self.overlay_glyphs = None;

        let mark = self.rollback_mark(scratch);
        let parallel_cmd_start = scratch.glyph_cmds.len();
        let start_generation = renderer.text.glyph_atlas_generation();
        let given_back = GivenBack::among(range.end - prefix_end);
        let shared = WorkerShared {
            scene: run.segment.scene,
            ops: run.segment.ops,
            tail_start: prefix_end,
            tail_end: range.end,
            scale: run.segment.scale,
            viewport: run.viewport,
            viewport_rect,
            draw_texts: Texts::under(&renderer.ablation),
            snapshot: renderer.text.glyph_table_snapshot(),
            given_back: &given_back,
        };

        let num_pieces = (range.end - prefix_end).div_ceil(PIECE_OPS);
        let mut compiled = run_pieces_in_parallel(shared, num_pieces, plan.threads);
        if given_back.is_too_many() {
            return self.plain_ops(
                (renderer, scratch),
                prefix_end..range.end,
                viewport_rect,
                run,
            );
        }
        renderer.text.touch_glyph_table_slots(&compiled.used_slots);
        let chunks = scratch.glyph_instances.plain_chunks_mut();
        let mut quad_buffer_base = 0;
        for (i, arena) in compiled.arenas.iter_mut().enumerate() {
            let idx = chunks.push_buffer(std::mem::take(&mut arena.quads));
            if i == 0 {
                quad_buffer_base = idx;
            }
        }

        let mut state = ParallelMergeState {
            pending: PendingMerge {
                solids: Vec::with_capacity(num_pieces),
                occluders: false,
                glyph_cmds: None,
                glyph_union: None,
                remaining_records: compiled.total_solids.max(self.remaining_shape_records),
            },
            solid_key: plan.solid_key,
            quad_buffer_base,
            fallback_buffer: None,
        };

        let status = self.merge_parallel_pieces(
            (renderer, scratch),
            (viewport_rect, run),
            &compiled,
            &mut state,
            start_generation,
        )?;
        // Immediately drop all solid bodies, curves, steps and piece metadata
        // before pass buffer upload maps the glyph staging ring.
        drop(compiled);
        if status == AtlasStatus::Changed {
            self.rollback_parallel_tail(renderer, scratch, &mark);
            return self.plain_ops(
                (renderer, scratch),
                prefix_end..range.end,
                viewport_rect,
                run,
            );
        }
        self.overlay_glyphs = None;
        scratch
            .glyph_instances
            .plain_chunks_mut()
            .push_cmd_range(parallel_cmd_start..scratch.glyph_cmds.len());
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AtlasStatus {
    Unchanged,
    Changed,
}

fn record_piece_stats(renderer: &GpuRenderer, glyph_runs: u32, glyph_hits: u32) {
    for _ in 0..glyph_runs {
        renderer.frame_stats.record_text_glyph_run_collected();
    }
    if glyph_hits > 0 {
        renderer
            .frame_stats
            .record_text_glyph_atlas_hits(glyph_hits);
    }
}
