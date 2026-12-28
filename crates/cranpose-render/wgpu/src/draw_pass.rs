use std::iter::Peekable;

use cranpose_ui_graphics::{Rect, expand_rect};

use crate::{
    frame_graph::FrameCommandRecorder,
    geometry::SegmentTransform,
    idle_pool::FrameScratch,
    render::{ArenaPlacement, GpuRenderer, PassDepth, TargetRect, ViewportUniformParams},
    run_store::{RunDrawCall, run_has_shapes},
    scene::{DrawOpKind, clip_holds},
    scissor::{intersect_target_rects, target_rect_within},
    shape_pipelines::PipelineDemand,
};

mod batch;
mod composite_items;
pub(crate) use batch::RunCalls;
use batch::{Batch, CompositeSlot};
mod item;
use item::{Item, ShapeItem};
mod held_draws;
use held_draws::{GlyphLane, HeldCmds, HeldDraws, ShapeLane};
mod held_run;
use held_run::HeldRun;
mod tracked_pass;
pub(crate) use tracked_pass::TrackedPass;
mod op_items;
pub(crate) use op_items::segment_draws_anything;
use op_items::{OpCulling, OpItems, PassItems, Texts, merge_items, segment_viewport_rect};
mod op_bounds;
use op_bounds::placed_snapped_bounds;
pub(crate) use op_bounds::{op_draw_bounds, op_is_visible_in_rect};
mod pass_target;
pub(crate) use pass_target::PassTarget;
pub(crate) mod pass_segment;
use pass_segment::OpsScope;
pub(crate) use pass_segment::{FirstRun, PassSegment, PassSegments, SegmentLayout};
mod resolved_composite;
pub(crate) use resolved_composite::{ResolvedComposite, ResolvedCompositeKind, SourceContent};
mod encode_pass;
mod interiors_first;
mod mixed_turns;
mod overlay_batches;
mod overlay_items;
#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
mod parallel_plain_ops;
mod part_order;
mod pass_buffers;
mod pass_scratch;
mod retained;
mod segment_run;
mod shape_reach;
mod target_space;
mod unpainted;
mod window_cut;
pub(crate) use interiors_first::lays_interiors_first;
pub(crate) use pass_scratch::{EncodeScratch, PassScratch, PassWindowScratch};
use segment_run::{ArenaClip, ClipHold, SegmentBinding, SegmentRun};
use shape_reach::{RunReach, unclipped_reach};
pub(crate) use target_space::mask_in_target;
use unpainted::Unpainted;
pub(crate) use window_cut::{WindowCut, WindowScissors};

/// Turns the segments of one pass into batches, one item run at a time.
struct PassPrep<'a, 's, C> {
    recorder: &'a mut C,
    target: PassTarget<'a>,
    layout: SegmentLayout,
    load_op: wgpu::LoadOp<wgpu::Color>,
    batches: FrameScratch<Batch>,
    /// The arena chunk shapes are being appended to, kept open across held
    /// draws.
    chunk: Option<usize>,
    held: HeldDraws,
    // The runs held behind the held glyphs and images, drawn after them.
    held_runs: Vec<HeldRun<'s>>,
    /// Whether the pass has a depth buffer its opaque interiors fill first.
    depth: PassDepth,
    /// Whether the pass's flat and turned segments alternate often enough
    /// that its shapes draw with the pipeline telling them apart per record.
    mixed_turns: bool,
    /// The last glyph batch pushed, which a later draw under its binding
    /// may extend.
    overlay_glyphs: Option<overlay_batches::GlyphBatchPlace>,
    /// The viewport of the last image batch pushed, which a later image
    /// draw under it may extend.
    overlay_images: Option<ViewportUniformParams>,
    /// The pass-order index the next shape batch's records start at.
    depth_seq: u32,
    // What the open chunk and held glyphs draw with.
    open: Option<SegmentBinding>,
    arena_draws: FrameScratch<RunDrawCall>,
    meshes: crate::mesh_fallback::PassMeshes,
    pipelines: PipelineDemand,
    depth_keys: Option<PipelineDemand>,
    chunk_start: usize,
    chunk_base: u32,
    chunk_slot: Option<usize>,
    chunk_clip: Option<TargetRect>,
    chunk_scissor: Option<TargetRect>,
    clip_scissor: crate::render::clip_scissor::Last,
    // Remaining shape records expected from the current full-scene segment.
    remaining_shape_records: usize,
    // What the open chunk's records since its last cut can colour.
    unpainted: Unpainted,
}

impl<'a, 's, C: FrameCommandRecorder> PassPrep<'a, 's, C> {
    fn new(
        recorder: &'a mut C,
        (target, layout, load_op): (PassTarget<'a>, SegmentLayout, wgpu::LoadOp<wgpu::Color>),
        (depth, depth_keys): (PassDepth, Option<PipelineDemand>),
        mixed_turns: bool,
        scratch: &mut PassScratch,
    ) -> Self {
        Self {
            recorder,
            target,
            layout,
            load_op,
            batches: std::mem::take(&mut scratch.batches),
            chunk: None,
            held: std::mem::take(&mut scratch.held),
            held_runs: Vec::new(),
            depth,
            mixed_turns,
            overlay_glyphs: None,
            overlay_images: None,
            depth_seq: 0,
            open: None,
            arena_draws: std::mem::take(&mut scratch.arena_draws),
            meshes: std::mem::take(&mut scratch.meshes),
            pipelines: std::mem::take(&mut scratch.pipelines),
            depth_keys,
            chunk_start: 0,
            chunk_base: 0,
            chunk_slot: None,
            chunk_clip: None,
            chunk_scissor: None,
            clip_scissor: Default::default(),
            remaining_shape_records: 0,
            unpainted: Unpainted::reusing(std::mem::take(&mut scratch.unpainted)),
        }
    }

    fn target_size(&self) -> (u32, u32) {
        (self.target.width, self.target.height)
    }

    fn segments(
        &mut self,
        renderer: &mut GpuRenderer,
        segments: PassSegments<'s>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        if let Some(only) = segments.single() {
            batch::reserve_single_batch(&mut self.batches, &only);
            return self.segment(renderer, &only, scratch);
        }
        batch::reserve_planned_batches(&mut self.batches, segments);
        match self.layout {
            SegmentLayout::Stacked => segments.iter().enumerate().try_for_each(|(i, s)| {
                CompositeSlot::begin(scratch, i, &s);
                self.segment(renderer, &s, scratch)
            }),
            SegmentLayout::SideBySide { .. } => {
                batch::side_by_side_groups(segments).try_for_each(|(i, m)| match m.single() {
                    Some(s) => {
                        CompositeSlot::begin(scratch, i, &s);
                        self.segment(renderer, &s, scratch)
                    }
                    None => self.members(renderer, m, scratch),
                })
            }
        }
    }

    fn viewport_of(&self, segment: &PassSegment<'_>) -> ViewportUniformParams {
        ViewportUniformParams {
            width: self.target.width,
            height: self.target.height,
            offset: segment.offset,
            transform: segment.transform,
            origin: [0.0; 2],
            depth_base: 0.0,
            viewport: self.layout.viewport(),
        }
    }

    // The open binding when it binds `bound` under `scissor`, else a fresh one.
    fn bind(
        &mut self,
        (renderer, scratch): (&mut GpuRenderer, &mut PassScratch),
        bound: ViewportUniformParams,
        scissor: Option<TargetRect>,
    ) -> SegmentBinding {
        match self.open {
            Some(open) if open.bound == bound && open.scissor == scissor => open,
            existing => {
                self.finish(renderer, scratch);
                let uniform_slot = match existing {
                    Some(open) if open.bound == bound => open.uniform_slot,
                    _ => renderer
                        .viewport_uniforms
                        .claim_viewport(&renderer.pipelines, bound),
                };
                let open = SegmentBinding {
                    uniform_slot,
                    bound,
                    scissor,
                };
                self.open = Some(open);
                // A batch pushed under another binding takes no later draws.
                self.overlay_glyphs = None;
                self.overlay_images = None;
                open
            }
        }
    }

    #[inline(never)]
    fn segment(
        &mut self,
        renderer: &mut GpuRenderer,
        segment: &PassSegment<'s>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        debug_assert!(
            segment.transform.is_identity() || segment.composites.is_empty(),
            "a transformed segment places its composites nowhere"
        );
        let viewport = self.viewport_of(segment);
        let bound = ViewportUniformParams {
            transform: SegmentTransform::Identity,
            ..viewport
        };
        let binding = self.bind((renderer, scratch), bound, segment.scissor);
        let turns = crate::render::ShapeTurns::of(viewport.transform, self.mixed_turns);
        let run = SegmentRun::new(segment, viewport, binding, ([0.0; 2], None), turns);
        let viewport_rect = segment_viewport_rect(self.target, segment);
        if !segment.scene.retained_spans().is_empty()
            && self.can_use_retained_spans(segment, renderer.ablation)
        {
            self.remaining_shape_records = 0;
            return self.segment_retained_spans(renderer, segment, &run, viewport_rect, scratch);
        }
        self.remaining_shape_records = 0;
        let plain_ops_only = segment.composites.is_empty()
            && match segment.ops_scope {
                OpsScope::CutPlain => true,
                OpsScope::CutMixed => false,
                OpsScope::Whole => {
                    segment.scene.shadow_draws().is_empty()
                        && segment.scene.rrect_shadows().is_empty()
                        && segment.scene.images().is_empty()
                }
            };
        #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
        let parallel_plan = (segment.ops.len() >= parallel_plain_ops::MIN_PARALLEL_OPS
            && plain_ops_only)
            .then(|| self.parallel_plain_ops_plan(renderer, &(0..segment.ops.len()), &run))
            .flatten();
        if segment.ops.len() == segment.scene.draw_ops().len() {
            #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
            let reserve_plain = parallel_plan.is_none();
            #[cfg(any(target_arch = "wasm32", target_os = "zkvm"))]
            let reserve_plain = true;
            if reserve_plain
                && segment.transform.is_identity()
                && !renderer.ablation.text
                && scratch.glyph_instances.needs_plain_reserve()
            {
                scratch
                    .glyph_instances
                    .reserve_plain(segment.scene.glyph_count());
            }
            if renderer.run_store.needs_record_hint() {
                self.remaining_shape_records = segment.scene.shape_record_count();
            }
        }
        if plain_ops_only {
            #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
            if let Some(plan) = parallel_plan {
                return self.plain_ops_parallel(
                    (renderer, scratch),
                    plan,
                    0..segment.ops.len(),
                    viewport_rect,
                    &run,
                );
            }
            #[cfg(not(target_arch = "wasm32"))]
            if OpCulling::of(segment) == OpCulling::CutIdentity {
                return self.plain_ops_cut(
                    (renderer, scratch),
                    0..segment.ops.len(),
                    viewport_rect,
                    &run,
                );
            }
            return self.plain_ops(
                (renderer, scratch),
                0..segment.ops.len(),
                viewport_rect,
                &run,
            );
        }
        let mut items = merge_items(
            segment,
            viewport_rect,
            self.target_size(),
            Texts::under(&renderer.ablation),
        )
        .peekable();
        self.items(renderer, &mut items, &run, scratch)
    }

    // Draws the ops `range` of the run's segment, none of them an image or a
    // shadow. On native targets, uncut segments compile without per-op culling
    // branches while identity-transform cut segments specialize in `plain_ops_cut`.
    #[inline(never)]
    fn plain_ops(
        &mut self,
        (renderer, scratch): (&mut GpuRenderer, &mut PassScratch),
        range: std::ops::Range<usize>,
        viewport_rect: Rect,
        run: &SegmentRun<'s, '_>,
    ) -> Result<(), String> {
        #[cfg(target_arch = "wasm32")]
        let culling = OpCulling::of(run.segment);
        #[cfg(not(target_arch = "wasm32"))]
        let culling = OpCulling::Whole;
        self.plain_ops_with_culling((renderer, scratch), range, viewport_rect, run, culling)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    fn plain_ops_cut(
        &mut self,
        (renderer, scratch): (&mut GpuRenderer, &mut PassScratch),
        range: std::ops::Range<usize>,
        viewport_rect: Rect,
        run: &SegmentRun<'s, '_>,
    ) -> Result<(), String> {
        self.plain_ops_with_culling(
            (renderer, scratch),
            range,
            viewport_rect,
            run,
            OpCulling::CutIdentity,
        )
    }

    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(
            clippy::inline_always,
            reason = "constant-folds `culling` in `plain_ops` and `plain_ops_cut` so uncut frames take zero extra branches"
        )
    )]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    fn plain_ops_with_culling(
        &mut self,
        (renderer, scratch): (&mut GpuRenderer, &mut PassScratch),
        range: std::ops::Range<usize>,
        viewport_rect: Rect,
        run: &SegmentRun<'s, '_>,
        culling: OpCulling,
    ) -> Result<(), String> {
        let segment = run.segment;
        let scene = segment.scene;
        let scale = segment.scale;
        let draw_texts = Texts::under(&renderer.ablation) == Texts::Drawn;
        for (op_index, op) in range.clone().zip(&segment.ops[range]) {
            match op.kind() {
                DrawOpKind::Run(index) => {
                    let draw = scene.run(index);
                    if run_has_shapes(draw)
                        && let Some(bounds) = culling.run_bounds(draw, viewport_rect, scale)
                    {
                        let window = (op_index == 0)
                            .then(|| segment.first_run_window.clone())
                            .flatten();
                        self.run_item(
                            renderer,
                            (ShapeItem::Run(draw), window, bounds),
                            (run, scratch),
                        );
                    }
                }
                DrawOpKind::SolidFill(index) => {
                    let fill = scene.solid_fill(index);
                    if let Some(bounds) = culling.solid_fill_bounds(fill, viewport_rect, scale) {
                        let window = (op_index == 0)
                            .then(|| segment.first_run_window.clone())
                            .flatten();
                        self.run_item(
                            renderer,
                            (ShapeItem::Solid(fill), window, bounds),
                            (run, scratch),
                        );
                    }
                }
                DrawOpKind::Text(index) => {
                    if draw_texts {
                        let text = scene.text(index);
                        if let Some(geometry) = culling.text_geometry(text, viewport_rect, scale) {
                            self.text_item(renderer, (text, geometry), run, scratch)?;
                        }
                    }
                }
                DrawOpKind::RetainedChunk(index) => {
                    let chunk_ref = scene.retained_chunk(index);
                    if culling.retained_chunk_visible(chunk_ref.bounds, viewport_rect) {
                        self.replay_retained_chunk(renderer, chunk_ref, run, scratch)?;
                        if scratch.retained_miss {
                            return Ok(());
                        }
                    }
                }
                DrawOpKind::Image(_) | DrawOpKind::Shadow(_) | DrawOpKind::RRectShadow(_) => {
                    debug_assert!(false, "plain_ops draws no image and no shadow");
                }
            }
        }
        Ok(())
    }

    // Draws side-by-side atlas members in lockstep under one shared binding.
    #[inline(never)]
    fn members(
        &mut self,
        renderer: &mut GpuRenderer,
        members: PassSegments<'s>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let Some(first) = members.first() else {
            return Ok(());
        };
        self.remaining_shape_records = 0;
        let bound = ViewportUniformParams {
            offset: [0.0; 2],
            ..self.viewport_of(&first)
        };
        let binding = self.bind((renderer, scratch), bound, None);
        let turns = crate::render::ShapeTurns::of(SegmentTransform::Identity, self.mixed_turns);
        let ops = members.max_ops();
        for op_index in 0..ops {
            for member in 0..members.len() {
                if op_index >= members.ops_len_at(member) {
                    continue;
                }
                let segment = members.at(member);
                let op = segment.ops[op_index];
                let run = SegmentRun::member(&segment, self.viewport_of(&segment), binding, turns);
                let viewport_rect = segment_viewport_rect(self.target, &segment);
                if !op.kind().is_image_or_shadow() {
                    let only = op_index..op_index + 1;
                    self.plain_ops((renderer, scratch), only, viewport_rect, &run)?;
                    continue;
                }
                let window = (op_index == 0)
                    .then(|| segment.first_run_window.clone())
                    .flatten();
                let mut items = PassItems::single_op(
                    segment.scene,
                    op,
                    window,
                    (
                        viewport_rect,
                        segment.scale,
                        Texts::under(&renderer.ablation),
                    ),
                )
                .peekable();
                self.items(renderer, &mut items, &run, scratch)?;
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn items(
        &mut self,
        renderer: &mut GpuRenderer,
        items: &mut Peekable<PassItems<'s>>,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        while let Some(item) = items.peek() {
            match item {
                Item::Run(..) => {
                    self.run_items(renderer, items, (run, scratch));
                    continue;
                }
                Item::Image(_) => {
                    self.image_items(renderer, items, run, scratch)?;
                    continue;
                }
                Item::Text(text, geometry) => {
                    self.text_item(renderer, (text, *geometry), run, scratch)?;
                }
                Item::RRectShadow(_) => {
                    self.shadow_run(renderer, items, run, scratch);
                    continue;
                }
                Item::Composite(composite) => {
                    let held = self.prepare_composite_lane(renderer, composite, run, scratch);
                    self.composite_item(renderer, (composite, held), run, scratch)?;
                }
                Item::RetainedChunk(chunk_ref) => {
                    self.replay_retained_chunk(renderer, chunk_ref, run, scratch)?;
                    if scratch.retained_miss {
                        return Ok(());
                    }
                }
            }
            items.next();
        }
        Ok(())
    }

    // Draws what the open binding still holds; the next segment binds afresh.
    fn finish(&mut self, renderer: &mut GpuRenderer, scratch: &mut PassScratch) {
        if let Some(open) = self.open.take() {
            self.flush(renderer, open, scratch);
        }
    }

    fn open_chunk(&mut self, renderer: &mut GpuRenderer) -> usize {
        let open = renderer.open_arena(self.remaining_shape_records);
        self.chunk = Some(open);
        self.chunk_start = self.arena_draws.len();
        self.chunk_base = self.depth_seq;
        self.chunk_slot = None;
        open
    }

    // The uniform slot the open chunk's batches bind.
    fn chunk_uniform_slot(&mut self, renderer: &mut GpuRenderer, binding: SegmentBinding) -> usize {
        if let Some(slot) = self.chunk_slot {
            return slot;
        }
        let slot = if self.depth.is_on()
            && (self.chunk_base as f32).to_bits() != binding.bound.depth_base.to_bits()
        {
            renderer.viewport_uniforms.claim_viewport(
                &renderer.pipelines,
                ViewportUniformParams {
                    depth_base: self.chunk_base as f32,
                    ..binding.bound
                },
            )
        } else {
            binding.uniform_slot
        };
        self.chunk_slot = Some(slot);
        slot
    }

    // Closes the open arena chunk and lays down its opaque interiors.
    fn close_chunk(&mut self, renderer: &mut GpuRenderer, binding: SegmentBinding) {
        let Some(open) = self.chunk.take() else {
            return;
        };
        self.unpainted.clear();
        let records = renderer.open_arena_records();
        self.remaining_shape_records = self
            .remaining_shape_records
            .saturating_sub(records as usize);
        let paint_start = self.arena_draws.len();
        renderer.close_arena(open, &mut self.arena_draws);
        let end = self.arena_draws.len();
        self.mesh_arena(renderer, binding, paint_start..end);
        if end == self.chunk_start {
            return;
        }
        let uniform_slot = self.chunk_uniform_slot(renderer, binding);
        if self.depth.is_on() {
            self.depth_seq = self.depth_seq.saturating_add(records);
        }
        self.batches.push(Batch::Arena {
            chunk: open,
            uniform_slot,
            paint: paint_start..end,
            interiors: Some(self.chunk_start..end),
            scissor: self.chunk_scissor,
            clip: self.chunk_clip,
        });
    }

    // Draws held items at the current chunk position and leaves the chunk open
    // so later records share one interior draw. When no chunk is open yet,
    // front held items emit first and any chunk opened for behind runs stays
    // open for following shapes.
    fn draw_held(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        scratch: &mut PassScratch,
    ) -> Option<u32> {
        let open_base = self.cut_open_chunk(renderer, binding);
        let held = self.held.take();
        let behind = held.behind;
        self.push_held(renderer, binding, held, open_base, scratch);
        if behind {
            return self.draw_behind(renderer, binding, scratch);
        }
        open_base.filter(|_| self.depth.is_on())
    }

    // Draws the open chunk's paint so far and returns the place of the next
    // record, which the held draws and a following draw take.
    fn cut_open_chunk(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
    ) -> Option<u32> {
        if let Some(open) = self.chunk {
            self.cut_paint(renderer, binding, open);
        }
        self.open_place(renderer)
    }

    // The place of the open chunk's next record.
    fn open_place(&self, renderer: &GpuRenderer) -> Option<u32> {
        self.chunk
            .map(|_| self.depth_seq.saturating_add(renderer.open_arena_records()))
    }

    // The place of a draw that goes ahead of the open chunk's records since its
    // last cut, all of which it misses or lies under. It is the place of the
    // first of them, since a cut may move each of the others.
    fn place_ahead(&self, renderer: &GpuRenderer) -> Option<u32> {
        self.chunk
            .map(|_| self.depth_seq.saturating_add(renderer.cut_arena_records()))
    }

    // Draws what is held behind the glyphs and images, which are drawn: its
    // runs join the chunk and paint, and the glyphs held behind draw over
    // them. Returns the place after them in a pass with a depth buffer.
    fn draw_behind(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        scratch: &mut PassScratch,
    ) -> Option<u32> {
        let mut runs = std::mem::take(&mut self.held_runs);
        for mut held in runs.drain(..) {
            let (snapped, window) = FirstRun::split(held.window.take());
            let run = held.as_run();
            let mut reach = RunReach::new(held.draw, held.bounds, &run);
            if let Some(color) = snapped {
                self.append_run(renderer, (held.draw, 0..1), &mut reach, &run);
                renderer.run_store.recolor_last_arena_body(color);
            }
            if held.draw.record_count() > window.start {
                self.append_run(renderer, (held.draw, window), &mut reach, &run);
            }
        }
        self.held_runs = runs;
        let base = self.cut_open_chunk(renderer, binding);
        if scratch.glyph_instances.holds_behind() {
            let cmds = scratch
                .glyph_instances
                .release_behind(&mut scratch.glyph_cmds);
            self.push_glyphs(renderer, binding, cmds, base, scratch);
        }
        base.filter(|_| self.depth.is_on())
    }

    /// Lays out as fallback triangles the chunk's draws in `range`, just
    /// cut or closed, whose shape pipelines still compile, placed as the
    /// chunk's uniform places them.
    fn mesh_arena(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        range: std::ops::Range<usize>,
    ) {
        let viewport = ViewportUniformParams {
            depth_base: self.depth_seq as f32,
            ..binding.bound
        };
        renderer.mesh_arena_draws(
            viewport,
            range,
            &self.arena_draws,
            self.depth,
            &mut self.meshes,
        );
    }

    /// Paints the open chunk's draws since its last cut, under the clip
    /// their records share, and keeps the chunk open.
    fn cut_paint(&mut self, renderer: &mut GpuRenderer, binding: SegmentBinding, open: usize) {
        self.unpainted.clear();
        let paint_start = self.arena_draws.len();
        renderer.cut_arena(open, &mut self.arena_draws);
        let end = self.arena_draws.len();
        if end > paint_start {
            self.mesh_arena(renderer, binding, paint_start..end);
            let uniform_slot = self.chunk_uniform_slot(renderer, binding);
            self.batches.push(Batch::Arena {
                chunk: open,
                uniform_slot,
                paint: paint_start..end,
                interiors: None,
                scissor: self.chunk_scissor,
                clip: self.chunk_clip,
            });
        }
    }

    // Viewport a text draws its glyphs under, placed at the open chunk's
    // current depth offset so later records do not touch held text.
    #[inline]
    fn text_viewport(
        &self,
        renderer: &GpuRenderer,
        run: &SegmentRun<'s, '_>,
    ) -> ViewportUniformParams {
        if !self.depth.is_on() {
            return run.viewport;
        }
        let open = self.chunk.map_or(0, |_| renderer.open_arena_records());
        ViewportUniformParams {
            depth_base: self.depth_seq.saturating_add(open) as f32,
            ..run.viewport
        }
    }

    /// Reserves the pass-order indices of the records of the run draws in
    /// `draws`, which are instanced from their table's start.
    fn take_depth_range(&mut self, draws: std::ops::Range<usize>) {
        let records = self.arena_draws[draws]
            .iter()
            .map(|draw| draw.records.end)
            .max()
            .unwrap_or(0);
        self.depth_seq = self.depth_seq.saturating_add(records);
    }

    /// Draws everything held: the open chunk's shapes, then the held draws
    /// above them.
    fn flush(
        &mut self,
        renderer: &mut GpuRenderer,
        binding: SegmentBinding,
        scratch: &mut PassScratch,
    ) {
        if self.chunk.is_some() && self.held.has_behind() {
            self.draw_held(renderer, binding, scratch);
        }
        self.close_chunk(renderer, binding);
        let held = self.held.take();
        let behind = held.behind;
        self.push_held(renderer, binding, held, None, scratch);
        if behind {
            self.draw_behind(renderer, binding, scratch);
            self.close_chunk(renderer, binding);
        }
    }

    // How an arena run's clip applies: rect clips become paint scissors and
    // shader tests handle the rest. Members test rect clips in-shader to stay
    // in one batch, scissoring to their slot.
    fn arena_clip(&mut self, reach: &mut RunReach<'_, 's, '_>) -> ArenaClip {
        let (draw, run) = (reach.draw, reach.run);
        let placement = draw.placement();
        let clip = self
            .clip_scissor
            .arena(placement, run.segment.scale, &run.viewport);
        let Some(slot) = run.slot else {
            let paint = ArenaClip::unslotted_paint(placement, clip);
            let hold = if paint.is_some_and(|scissor| self.clip_holds_run(draw, run, scissor)) {
                ClipHold::Held
            } else {
                ClipHold::Cut
            };
            return ArenaClip::from_unslotted(placement, paint, hold, run.binding.scissor);
        };
        let paint = clip.filter(|_| placement.clip_rounded());
        let reach = reach.get().and_then(|reach| match clip {
            Some(clip) => intersect_target_rects(reach, clip),
            None => Some(reach),
        });
        ArenaClip {
            paint,
            tested: crate::render::SegmentClip::of(placement, paint.is_some()),
            chunk: reach
                .is_some_and(|reach| !target_rect_within(reach, slot))
                .then_some(slot),
        }
    }

    // Whether the rect clip whose scissor is `scissor` keeps every pixel the
    // records of `draw` can colour. Asked only after a shadow drew since the
    // paint, as under a list of shadowed cards, for a scissor other than the
    // chunk's, and for a run whose rect stays within its clip but for the
    // snap and a pixel. A run that opens a chunk asks too: a scissor it took
    // would cut that chunk at the next card.
    fn clip_holds_run(
        &self,
        draw: ShapeItem<'_>,
        run: &SegmentRun<'s, '_>,
        scissor: TargetRect,
    ) -> bool {
        let scale = run.segment.scale;
        let placement = draw.placement();
        let bounds = draw.bounds();
        self.unpainted.follows_shadow()
            && Some(scissor) != self.chunk_clip
            && placement
                .clip()
                .is_some_and(|clip| clip_holds(expand_rect(clip, 2.0 / scale), bounds))
            && unclipped_reach(draw, placed_snapped_bounds(bounds, placement, scale), run)
                .is_some_and(|reach| target_rect_within(reach, scissor))
    }

    fn run_items(
        &mut self,
        renderer: &mut GpuRenderer,
        items: &mut Peekable<PassItems<'s>>,
        (run, scratch): (&SegmentRun<'s, '_>, &mut PassScratch),
    ) {
        while matches!(items.peek(), Some(Item::Run(..))) {
            let Some(Item::Run(draw, window, bounds)) = items.next() else {
                break;
            };
            self.run_item(renderer, (draw, window, bounds), (run, scratch));
        }
    }

    #[inline(never)]
    fn run_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (draw, window, bounds): (ShapeItem<'s>, Option<FirstRun>, Rect),
        (run, scratch): (&SegmentRun<'s, '_>, &mut PassScratch),
    ) {
        let mut reach = RunReach::new(draw, bounds, run);
        let stored_run = draw.as_run().filter(|r| renderer.run_is_stored(r));
        let lane = if self.held.is_empty() {
            ShapeLane::Chunk
        } else {
            self.held.place_shapes(reach.get())
        };
        match lane {
            ShapeLane::Chunk => {}
            ShapeLane::Behind(held) if stored_run.is_none() => {
                self.held.hold_shapes(held);
                self.held_runs
                    .push(HeldRun::new((draw, window, bounds), run));
                return;
            }
            ShapeLane::Behind(_) | ShapeLane::Flush => {
                self.draw_held(renderer, run.binding, scratch);
            }
        }
        let (snapped, window) = FirstRun::split(window);
        if let Some(color) = snapped {
            self.append_run(renderer, (draw, 0..1), &mut reach, run);
            renderer.run_store.recolor_last_arena_body(color);
            if draw.record_count() <= 1 {
                return;
            }
        }
        let Some(stored_draw) = stored_run else {
            self.append_run(renderer, (draw, window), &mut reach, run);
            return;
        };
        // The chunk stays open, its paint so far drawn first; `depth_seq`
        // moves past the stored run's places, which its later records skip.
        if let Some(open) = self.chunk {
            self.cut_paint(renderer, run.binding, open);
        }
        let open = self.chunk.map_or(0, |_| renderer.open_arena_records());
        let space = run.space().at_place(self.depth_seq.saturating_add(open));
        let batch = renderer.prepare_store_run(
            self.recorder,
            stored_draw,
            (space, &mut self.clip_scissor),
            &window,
            (self.depth, self.depth_keys.as_mut()),
            (&mut self.arena_draws, &mut self.pipelines),
        );
        renderer.mesh_store_run(
            stored_draw,
            space,
            batch.draws.clone(),
            &self.arena_draws,
            self.depth,
            &mut self.meshes,
        );
        if self.depth.is_on() {
            self.take_depth_range(batch.draws.clone());
        }
        self.batches.push(Batch::StoreRun {
            batch,
            scissor: run.segment.scissor,
        });
    }

    // Appends the records of `draw` in `window` to the open chunk, opening
    // and closing chunks as its clip and the chunk's room ask.
    fn append_run(
        &mut self,
        renderer: &mut GpuRenderer,
        (draw, window): (ShapeItem<'_>, std::ops::Range<u32>),
        reach: &mut RunReach<'_, 's, '_>,
        run: &SegmentRun<'s, '_>,
    ) {
        let total = draw.record_count().min(window.end);
        let mut from = window.start;
        if from >= total {
            return;
        }
        let clip = self.arena_clip(reach);
        if self.chunk.is_some() && clip.chunk != self.chunk_scissor {
            self.close_chunk(renderer, run.binding);
        }
        self.chunk_scissor = clip.chunk;
        if let Some(open) = self.chunk
            && clip.paint != self.chunk_clip
        {
            self.cut_paint(renderer, run.binding, open);
        }
        self.chunk_clip = clip.paint;
        let segment_clip = clip.tested;
        let mut newest = 0;
        let at = ArenaPlacement {
            space: run.space(),
            shift: run.shift,
            turns: run.turns,
            snap: run.snap,
            depth: self.depth,
        };
        while from < total {
            if self
                .chunk
                .is_some_and(|open| !draw.arena_accepts(renderer, open))
            {
                self.close_chunk(renderer, run.binding);
            }
            let open = self.chunk.unwrap_or_else(|| self.open_chunk(renderer));
            let depth_skip = self.depth_seq - self.chunk_base;
            let taken = match draw {
                ShapeItem::Run(run_draw) => renderer.append_arena_run(
                    open,
                    run_draw,
                    from..total,
                    (at, depth_skip),
                    segment_clip,
                    (&mut self.pipelines, self.depth_keys.as_mut(), &mut || {
                        self.unpainted.oldest_draw(reach)
                    }),
                ),
                ShapeItem::Solid(solid) => renderer.append_arena_solid(
                    open,
                    solid,
                    (at, depth_skip),
                    segment_clip,
                    (&mut self.pipelines, self.depth_keys.as_mut(), &mut || {
                        self.unpainted.oldest_draw(reach)
                    }),
                ),
            };
            if taken.records == 0 {
                self.close_chunk(renderer, run.binding);
                continue;
            }
            newest = taken.newest;
            from += taken.records;
        }
        // The open chunk holds the records a close in the loop left.
        if from > window.start {
            self.unpainted.mark(reach, newest);
        }
    }
}

#[cfg(test)]
#[path = "tests/draw_pass_tests.rs"]
mod tests;
