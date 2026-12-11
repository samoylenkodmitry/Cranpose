use std::iter::Peekable;

use cranpose_ui_graphics::{BlendMode, Rect, expand_rect};

use crate::{
    effect_renderer::{
        BlitDest, CompositeBatchItem, ProjectiveCompositeItem, QuadPlacement,
        ShaderCompositeBatchItem,
    },
    frame_graph::FrameCommandRecorder,
    geometry::SegmentTransform,
    instant_triangles::{InstantBlend, InstantDraw, LayerTexels},
    pending_pipelines::PendingPipeline,
    render::{
        ArenaPlacement, GlyphDrawCmd, GpuRenderer, PassDepth, TargetRect, ViewportUniformParams,
        scissor_rect_for_rect, supported_blend_mode,
    },
    rrect_shadow::{ShadowInstance, append_shadow_instances, rrect_shadow_bounds},
    run_store::RunDrawCall,
    scene::{RunDraw, TextDraw},
    scissor::{intersect_scissors, intersect_target_rects, scissor_in_target, target_rect_within},
    shape_pipelines::PipelineDemand,
};

mod batch;
pub(crate) use batch::RunCalls;
use batch::{Batch, CompositeSlot};
mod item;
use item::Item;
mod held_draws;
use held_draws::{GlyphLane, HeldCmds, HeldDraws, ShapeLane};
mod held_run;
use held_run::HeldRun;
mod tracked_pass;
pub(crate) use tracked_pass::TrackedPass;
mod op_items;
pub(crate) use op_items::segment_draws_anything;
use op_items::{OpItems, Texts, merge_items, segment_viewport_rect};
mod op_bounds;
pub(crate) use op_bounds::{op_draw_bounds, op_is_visible_in_rect};
mod pass_target;
pub(crate) use pass_target::PassTarget;
pub(crate) mod pass_segment;
pub(crate) use pass_segment::{FirstRun, PassSegment, PassSegments, SegmentLayout};
mod resolved_composite;
pub(crate) use resolved_composite::{ResolvedComposite, ResolvedCompositeKind, SourceContent};
mod encode_pass;
mod interiors_first;
mod mixed_turns;
mod overlay_batches;
mod pass_buffers;
mod pass_scratch;
mod retained;
mod segment_run;
mod shape_reach;
mod target_space;
mod window_cut;
pub(crate) use interiors_first::lays_interiors_first;
pub(crate) use pass_scratch::{EncodeScratch, PassScratch, PassWindowScratch};
use segment_run::{ArenaClip, SegmentBinding, SegmentRun};
use shape_reach::RunReach;
use target_space::{dest_in_target, mask_in_target, translate_inverse};
pub(crate) use window_cut::WindowCut;

/// Turns the segments of one pass into batches, one item run at a time.
struct PassPrep<'a, 's, C> {
    recorder: &'a mut C,
    target: PassTarget<'a>,
    layout: SegmentLayout,
    load_op: wgpu::LoadOp<wgpu::Color>,
    batches: Vec<Batch>,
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
    arena_draws: Vec<RunDrawCall>,
    meshes: crate::mesh_fallback::PassMeshes,
    pipelines: PipelineDemand,
    depth_keys: Option<PipelineDemand>,
    chunk_start: usize,
    chunk_base: u32,
    chunk_slot: Option<usize>,
    chunk_clip: Option<TargetRect>,
    chunk_scissor: Option<TargetRect>,
    clip_scissor: crate::render::clip_scissor::Last,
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
            _ => {
                self.finish(renderer, scratch);
                let open = SegmentBinding {
                    uniform_slot: renderer
                        .viewport_uniforms
                        .claim_viewport(&renderer.pipelines, bound),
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
            transform: SegmentTransform::IDENTITY,
            ..viewport
        };
        let binding = self.bind((renderer, scratch), bound, segment.scissor);
        let turns = crate::render::ShapeTurns::of(viewport.transform, self.mixed_turns);
        let run = SegmentRun::new(segment, viewport, binding, ([0.0; 2], None), turns);
        let viewport_rect = segment_viewport_rect(self.target, segment);
        if !segment.scene.retained_spans().is_empty()
            && self.can_use_retained_spans(segment, renderer.ablation)
        {
            return self.segment_retained_spans(renderer, segment, &run, viewport_rect, scratch);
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
        let bound = ViewportUniformParams {
            offset: [0.0; 2],
            ..self.viewport_of(&first)
        };
        let binding = self.bind((renderer, scratch), bound, None);
        let turns = crate::render::ShapeTurns::of(SegmentTransform::IDENTITY, self.mixed_turns);
        let ops = members.max_ops();
        let total_runs: usize = (0..members.len()).map(|i| members.runs_len_at(i)).sum();
        renderer.run_store.reserve_arena_placements(total_runs);
        for op_index in 0..ops {
            for segment in members.iter() {
                let Some(op) = segment.ops.get(op_index) else {
                    continue;
                };
                let run = SegmentRun::member(&segment, self.viewport_of(&segment), binding, turns);
                let window = (op_index == 0)
                    .then(|| segment.first_run_window.clone())
                    .flatten();
                let viewport_rect = segment_viewport_rect(self.target, &segment);
                let mut items = OpItems::of(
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

    #[inline]
    fn items(
        &mut self,
        renderer: &mut GpuRenderer,
        items: &mut Peekable<impl Iterator<Item = Item<'s>>>,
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
                    let held = self.draw_held(renderer, run.binding, scratch);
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

    fn open_chunk(&mut self, renderer: &mut GpuRenderer, expected_runs: usize) -> usize {
        let open = renderer.open_arena(expected_runs);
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
        let slot = if self.depth.is_on() {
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
        let records = renderer.open_arena_records();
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
        let glyph_cmds = &mut scratch.glyph_cmds;
        self.push_held(renderer, binding, (held, glyph_cmds), open_base);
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
        self.chunk.map(|open| {
            self.cut_paint(renderer, binding, open);
            self.depth_seq.saturating_add(renderer.open_arena_records())
        })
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
        let base = self.chunk.map(|open| {
            self.cut_paint(renderer, binding, open);
            self.depth_seq.saturating_add(renderer.open_arena_records())
        });
        if scratch.glyph_instances.holds_behind() {
            let cmds = scratch
                .glyph_instances
                .release_behind(&mut scratch.glyph_cmds);
            self.push_glyphs(renderer, binding, (cmds, &mut scratch.glyph_cmds), base);
        }
        base.filter(|_| self.depth.is_on())
    }

    /// Lays out as fallback triangles the chunk's draws in `range`, just
    /// cut or closed, whose shape pipelines still compile, placed as the
    /// chunk's uniform places them.
    fn mesh_arena(
        &mut self,
        renderer: &GpuRenderer,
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

    // Pushes `composite`, or `stand_in` instant triangles while its pipeline compiles.
    fn push_layer(
        &mut self,
        (renderer, run): (&mut GpuRenderer, &SegmentRun<'s, '_>),
        (composite, stand_in): (Batch, Option<(InstantBlend, PendingPipeline)>),
        (scissor, place): (Option<TargetRect>, Option<u32>),
        lay: impl FnOnce() -> std::ops::Range<u32>,
    ) -> bool {
        let pipelines = &renderer.pipelines;
        let Some((blend, waiting)) = pipelines.take_composite_stand_in(self.depth, stand_in) else {
            self.batches.push(composite);
            return true;
        };
        let slot = composite.composite_slot();
        let uniform_slot = self.placed_slot(renderer, run.binding, run.binding.bound, place);
        let draw = InstantDraw::layer(uniform_slot, blend, lay(), scissor, waiting);
        self.batches.push(Batch::Instant(slot, draw));
        false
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
        self.push_held(renderer, binding, (held, &mut scratch.glyph_cmds), None);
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
        let clip = self
            .clip_scissor
            .arena(&draw.placement, run.segment.scale, &run.viewport);
        let Some(slot) = run.slot else {
            return ArenaClip {
                paint: clip,
                tested: crate::render::SegmentClip::of(&draw.placement, clip.is_some()),
                chunk: run.binding.scissor,
            };
        };
        let paint = clip.filter(|_| draw.placement.clip_rounded());
        let reach = reach.get().and_then(|reach| match clip {
            Some(clip) => intersect_target_rects(reach, clip),
            None => Some(reach),
        });
        ArenaClip {
            paint,
            tested: crate::render::SegmentClip::of(&draw.placement, paint.is_some()),
            chunk: reach
                .is_some_and(|reach| !target_rect_within(reach, slot))
                .then_some(slot),
        }
    }

    fn run_items(
        &mut self,
        renderer: &mut GpuRenderer,
        items: &mut Peekable<impl Iterator<Item = Item<'s>>>,
        (run, scratch): (&SegmentRun<'s, '_>, &mut PassScratch),
    ) {
        while let Some(Item::Run(draw, window, bounds)) =
            items.next_if(|item| matches!(item, Item::Run(..)))
        {
            let mut reach = RunReach::new(draw, bounds, run);
            let stored = renderer.run_is_stored(draw);
            let lane = if self.held.is_empty() {
                ShapeLane::Chunk
            } else {
                self.held.place_shapes(reach.get())
            };
            match lane {
                ShapeLane::Chunk => {}
                ShapeLane::Behind(held) if !stored => {
                    self.held.hold_shapes(held);
                    self.held_runs
                        .push(HeldRun::new((draw, window, bounds), run));
                    continue;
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
                    continue;
                }
            }
            if !stored {
                self.append_run(renderer, (draw, window), &mut reach, run);
                continue;
            }
            // The chunk stays open, its paint so far drawn first; `depth_seq`
            // moves past the stored run's places, which its later records skip.
            if let Some(open) = self.chunk {
                self.cut_paint(renderer, run.binding, open);
            }
            let open = self.chunk.map_or(0, |_| renderer.open_arena_records());
            let space = run.space().at_place(self.depth_seq.saturating_add(open));
            let batch = renderer.prepare_store_run(
                self.recorder,
                draw,
                (space, &mut self.clip_scissor),
                &window,
                (self.depth, self.depth_keys.as_mut()),
                (&mut self.arena_draws, &mut self.pipelines),
            );
            renderer.mesh_store_run(
                draw,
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
    }

    // Appends the records of `draw` in `window` to the open chunk, opening
    // and closing chunks as its clip and the chunk's room ask.
    fn append_run(
        &mut self,
        renderer: &mut GpuRenderer,
        (draw, window): (&RunDraw, std::ops::Range<u32>),
        reach: &mut RunReach<'_, 's, '_>,
        run: &SegmentRun<'s, '_>,
    ) {
        let total = draw.record_count().min(window.end);
        let mut from = window.start;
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
                .is_some_and(|open| !renderer.arena_accepts(open, draw))
            {
                self.close_chunk(renderer, run.binding);
            }
            let open = self
                .chunk
                .unwrap_or_else(|| self.open_chunk(renderer, run.segment.scene.runs().len()));
            let taken = renderer.append_arena_run(
                open,
                draw,
                from..total,
                (at, self.depth_seq - self.chunk_base),
                segment_clip,
                (&mut self.pipelines, self.depth_keys.as_mut()),
            );
            if taken == 0 {
                self.close_chunk(renderer, run.binding);
                continue;
            }
            from += taken;
        }
    }

    /// Places the images starting a run of items: a src-over image is held
    /// beside the held glyphs, an image of another blend mode draws what is
    /// held and starts a batch of the images after it that share its mode.
    fn image_items(
        &mut self,
        renderer: &mut GpuRenderer,
        items: &mut Peekable<impl Iterator<Item = Item<'s>>>,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let Some(Item::Image(index)) = items.peek() else {
            unreachable!("an image run starts at an image");
        };
        let image = run.segment.scene.image(*index);
        if supported_blend_mode(image.blend_mode) != BlendMode::SrcOver {
            self.flush(renderer, run.binding, scratch);
            return self.image_run(renderer, items, run, scratch);
        }
        items.next();
        let viewport = run.image_viewport();
        if self.held.full()
            || self
                .held
                .image_viewport()
                .is_some_and(|held| held != viewport)
        {
            self.draw_held(renderer, run.binding, scratch);
        }
        let mark = scratch.image_mark();
        let mut parts = renderer.draw_parts();
        let images = (parts.images, &mut parts.upload);
        scratch.images.push_image_draw(image, run.space(), images)?;
        scratch.place_images(mark, run);
        if let Some(bounds) = scratch
            .images
            .cmds
            .get(mark.cmds)
            .map(crate::render::ImageDrawCmd::bounds)
        {
            if self.held.overlaps_behind(bounds) {
                self.draw_held(renderer, run.binding, scratch);
            }
            self.held
                .hold_image(mark.cmds..scratch.images.cmds.len(), viewport, bounds);
        }
        Ok(())
    }

    fn image_run(
        &mut self,
        renderer: &mut GpuRenderer,
        items: &mut Peekable<impl Iterator<Item = Item<'s>>>,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let Some(Item::Image(first)) = items.peek() else {
            unreachable!("image run starts at an image");
        };
        let scene = run.segment.scene;
        let blend_mode = supported_blend_mode(scene.image(*first).blend_mode);
        let mark = scratch.image_mark();
        while let Some(Item::Image(index)) = items.next_if(|item| {
            matches!(item, Item::Image(index) if supported_blend_mode(scene.image(*index).blend_mode) == blend_mode)
        }) {
            let image = scene.image(index);
            let mut parts = renderer.draw_parts();
            let images = (parts.images, &mut parts.upload);
            scratch.images.push_image_draw(image, run.space(), images)?;
        }
        scratch.place_images(mark, run);
        self.push_images(
            renderer,
            (run.binding, run.image_viewport()),
            mark.cmds..scratch.images.cmds.len(),
            (blend_mode, None),
        );
        Ok(())
    }

    // Draws a run of round rect shadows as one instanced batch after the
    // chunk's paint so far. The held draws they overlap draw first; the
    // others stay held, as they do past shapes they do not overlap, so the
    // shadow under each card of a list leaves its text and images to join
    // those of the next cards.
    fn shadow_run(
        &mut self,
        renderer: &mut GpuRenderer,
        items: &mut Peekable<impl Iterator<Item = Item<'s>>>,
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) {
        let start = scratch.shadow_instances.len();
        let scale = run.segment.scale;
        let mut clear = !self.held.full();
        while let Some(Item::RRectShadow(draw)) =
            items.next_if(|item| matches!(item, Item::RRectShadow(_)))
        {
            append_shadow_instances(draw, scale, &mut scratch.shadow_instances);
            clear = clear
                && rrect_shadow_bounds(draw, scale)
                    .and_then(|bounds| {
                        scissor_rect_for_rect(expand_rect(bounds, 1.0 / scale), scale, run.viewport)
                    })
                    .is_none_or(|reach| !self.held.overlaps(reach));
        }
        let end = scratch.shadow_instances.len();
        if start == end {
            return;
        }
        let place = if clear {
            self.cut_open_chunk(renderer, run.binding)
                .filter(|_| self.depth.is_on())
        } else {
            self.draw_held(renderer, run.binding, scratch)
        };
        let uniform_slot = self.placed_slot(renderer, run.binding, run.viewport, place);
        let scissor = run.segment.scissor;
        if let Some(waiting) = renderer.pipelines.shadows_stand_in(self.depth) {
            let parts = scratch.shadow_instances[start..end].iter();
            let indices = scratch.instant.lay_shadows(parts.map(ShadowInstance::part));
            let draw = InstantDraw::shadows(uniform_slot, indices, scissor, waiting);
            return self.batches.push(Batch::Instant(None, draw));
        }
        self.batches.push(Batch::Shadows {
            instances: start as u32..end as u32,
            uniform_slot,
            scissor,
        });
    }

    /// Draws one text as glyphs when its glyphs are in the atlas, held to
    /// join the previous glyph batch, else as image quads joining the
    /// previous src-over image batch.
    fn text_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (text, geometry): (&'s TextDraw, (Rect, f32)),
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let glyph_start = scratch.glyph_cmds.len();
        let instance_start = scratch.glyph_instances.plain.len();
        let viewport = self.text_viewport(renderer, run);
        let mut parts = renderer.draw_parts();
        let drew_glyphs = parts.text.append_text_glyph_draws(
            (text, geometry),
            (viewport, self.depth),
            run.segment.scale,
            &mut scratch.glyph_instances,
            &mut scratch.glyph_cmds,
            &mut parts.upload,
        );
        scratch.place_glyphs((instance_start, glyph_start), run);
        if drew_glyphs {
            let glyph_end = scratch.glyph_cmds.len();
            if glyph_start < glyph_end {
                let at = (instance_start, glyph_start);
                let mut held = glyph_start..glyph_end;
                match self.held.place_glyphs(&scratch.glyph_cmds[held.clone()]) {
                    GlyphLane::Front => {}
                    GlyphLane::Behind => {
                        self.held.hold_behind(&scratch.glyph_cmds[held]);
                        let glyphs = &mut scratch.glyph_instances;
                        glyphs.hold_behind(&mut scratch.glyph_cmds, at);
                        return Ok(());
                    }
                    GlyphLane::Flush => {
                        let glyphs = &mut scratch.glyph_instances;
                        glyphs.park(&mut scratch.glyph_cmds, at);
                        self.draw_held(renderer, run.binding, scratch);
                        held = scratch.glyph_instances.unpark(&mut scratch.glyph_cmds);
                    }
                }
                let cmds = &scratch.glyph_cmds[held.clone()];
                self.held.hold(held, cmds.iter().map(GlyphDrawCmd::bounds));
            }
            return Ok(());
        }
        self.flush(renderer, run.binding, scratch);
        let mark = scratch.image_mark();
        let mut parts = renderer.draw_parts();
        let images = (&mut scratch.images, parts.images);
        parts
            .text
            .append_text_image_draw_cmds(text, run.space(), images, &mut parts.upload)?;
        scratch.place_images(mark, run);
        self.push_images(
            renderer,
            (run.binding, run.image_viewport()),
            mark.cmds..scratch.images.cmds.len(),
            (BlendMode::SrcOver, None),
        );
        Ok(())
    }

    fn composite_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (composite, held): (&'s ResolvedComposite, Option<u32>),
        run: &SegmentRun<'s, '_>,
        scratch: &mut PassScratch,
    ) -> Result<(), String> {
        let slot = CompositeSlot::next(scratch, run.segment.composites, composite)?;
        let offset = run.segment.offset;
        let own = composite
            .scissor
            .and_then(|s| scissor_in_target(s, self.target_size(), offset));
        let Some(scissor) = intersect_scissors(own, run.segment.scissor)
            .filter(|_| composite.scissor.is_none() || own.is_some())
        else {
            return Ok(());
        };
        let dest = dest_in_target(composite.dest, offset);
        let place = held.or_else(|| self.composite_place());
        match &composite.kind {
            ResolvedCompositeKind::Blit {
                alpha,
                blend_mode,
                rounded_mask,
                sample_mode,
                source_viewport,
            } => {
                let item = CompositeBatchItem {
                    source: composite.source.as_ref(),
                    alpha: *alpha,
                    scissor,
                    rounded_mask: mask_in_target(*rounded_mask, offset),
                    blend_mode: supported_blend_mode(*blend_mode),
                    dest_viewport: Some(BlitDest {
                        rect: dest,
                        target: self.target_size(),
                    }),
                    source_viewport: *source_viewport,
                    sample_mode: *sample_mode,
                    depth: place.map(crate::render::pass_order_depth),
                };
                let (fx, dev) = (&mut renderer.effect_renderer, &renderer.device);
                let prepared = fx.prepare_composite_draw(self.recorder, dev, self.load_op, &item);
                let stand_in = fx.composite_stand_in(dev, &prepared);
                let (inst, layer) = (
                    &mut scratch.instant,
                    (Batch::Composite(slot, prepared), stand_in),
                );
                let pushed = self.push_layer((renderer, run), layer, (scissor, place), || {
                    let texels = LayerTexels::new(&composite.source, *source_viewport);
                    inst.lay_composite(composite.dest, texels, *alpha)
                });
                scratch.composite_draws += u32::from(pushed);
            }
            ResolvedCompositeKind::Shader { .. } => {
                let ok = self.shader_item(renderer, (slot, composite), (dest, scissor, offset))?;
                scratch.composite_draws += u32::from(ok);
            }
            ResolvedCompositeKind::Projective {
                dest,
                inverse,
                alpha,
                blend_mode,
                sample_mode,
                source_region,
            } => {
                let item = ProjectiveCompositeItem {
                    source: composite.source.as_ref(),
                    source_region: *source_region,
                    viewport: self.target_size(),
                    dest_strip: dest.strip().map(|[x, y]| [x - offset[0], y - offset[1]]),
                    dest_corners: dest.corners().len() as u32,
                    inverse: translate_inverse(*inverse, offset),
                    alpha: *alpha,
                    blend_mode: supported_blend_mode(*blend_mode),
                    sample_mode: *sample_mode,
                    scissor,
                    depth: place.map(crate::render::pass_order_depth),
                };
                let (fx, dev) = (&mut renderer.effect_renderer, &renderer.device);
                let prepared = fx.prepare_projective_composite_draw(self.recorder, dev, &item);
                let stand_in = fx.projective_stand_in(dev, &prepared);
                let (inst, layer) = (
                    &mut scratch.instant,
                    (Batch::Projective(slot, prepared), stand_in),
                );
                let _pushed = self.push_layer((renderer, run), layer, (scissor, place), || {
                    let strip = &dest.strip()[..dest.corners().len()];
                    let texels = LayerTexels::new(&composite.source, *source_region);
                    inst.lay_projective(strip, (*inverse, texels), *alpha)
                });
            }
        }
        Ok(())
    }

    // Prepares `composite`, drawn through its runtime shader, over `dest`
    // within `scissor`, both in the target, which starts `offset` into the
    // segment's device space.
    fn shader_item(
        &mut self,
        renderer: &mut GpuRenderer,
        (slot, composite): (CompositeSlot, &'s ResolvedComposite),
        (dest, scissor, offset): ((f32, f32, f32, f32), Option<TargetRect>, [f32; 2]),
    ) -> Result<bool, String> {
        let ResolvedCompositeKind::Shader {
            shader,
            layer_pixel_rect,
            source_region,
            source_logical_size,
            substrate_regions,
            rounded_mask,
            alpha,
        } = &composite.kind
        else {
            return Ok(false);
        };
        let Some(placement) = QuadPlacement::in_target(dest, self.target_size()) else {
            return Ok(false);
        };
        let item = ShaderCompositeBatchItem {
            source: composite.source.as_ref(),
            shader: shader.as_ref(),
            layer_pixel_rect: *layer_pixel_rect,
            source_region: *source_region,
            source_logical_size: *source_logical_size,
            substrate_regions: *substrate_regions,
            rounded_mask: mask_in_target(*rounded_mask, offset),
            alpha: *alpha,
            scissor,
            dest_viewport: dest,
            placement,
        };
        let prepared = renderer
            .effect_renderer
            .prepare_shader_draw(self.recorder, &renderer.device, &item)
            .ok_or_else(|| "shader composite preparation failed".to_string())?;
        self.batches.push(Batch::Shader(slot, prepared));
        Ok(true)
    }
}

#[cfg(test)]
#[path = "tests/draw_pass_tests.rs"]
mod tests;
