// Draws the runs of a pass: their shape pipelines' instanced strips, or
// fallback triangles for the draws that still wait for a pipeline.

use cranpose_ui_graphics::SliceSide;

use super::{
    ArenaPlacement, DrawSpace, GpuRenderer, PassDepth, RunStage, RunTier, SegmentClip,
    ShapePipelineKey, StoreRunBatch, ViewportUniformParams, iter_interior_run_draws,
};
use crate::{
    draw_pass::{RunCalls, TrackedPass},
    mesh_fallback::{MeshBlend, MeshRecords, PassMeshes, RunMeshes},
    pending_pipelines::PendingPipeline,
    run_store::{Appended, ArcTrig, ArenaBinding, PathLayout, PlacementData, RunDrawCall},
    scene::{RunDraw, SolidFillDraw},
    shape_pipelines::{DemandedPaint, PipelineDemand},
};

// The table that a draw instances.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Instances {
    Records(std::ops::Range<u32>),
    // The sides of path fills: each side with the next one is an instance.
    Sides(std::ops::Range<u32>),
}

// One draw call of a run batch's stage: its pipeline, the strip index
// buffer it binds and the indices and records it instances.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlannedRunDraw {
    pub(crate) key: ShapePipelineKey,
    pub(crate) band_class: u8,
    pub(crate) indices: std::ops::Range<u32>,
    pub(crate) instances: Instances,
    pub(crate) arc_trig: ArcTrig,
}

impl PlannedRunDraw {
    // A draw of the paint, as it was recorded.
    fn paint(draw: &RunDrawCall) -> Self {
        Self {
            key: draw.key,
            band_class: draw.band_class,
            indices: draw.indices(),
            instances: match draw.path_layout() {
                PathLayout::Records => Instances::Records(draw.records.clone()),
                PathLayout::Sides => Instances::Sides(draw.sides.clone()),
            },
            arc_trig: draw.arc_trig,
        }
    }

    fn path_layout(&self) -> PathLayout {
        match self.instances {
            Instances::Records(_) => PathLayout::Records,
            Instances::Sides(_) => PathLayout::Sides,
        }
    }
}

// What the two vertex buffers of a pass hold.
#[derive(Clone, Copy, PartialEq, Eq)]
enum VertexTables {
    // The bodies and the curves of records.
    Records,
    // The sides of paths, and the same list from its second side on.
    Sides,
    Other,
}

impl ArenaBinding<'_> {
    #[inline]
    fn bind_vertices(&self, pass: &mut TrackedPass<'_, '_>, tables: VertexTables) {
        match tables {
            VertexTables::Records => {
                for (slot, (buffer, offset)) in
                    (0..).zip(self.records.into_iter().zip(self.offsets))
                {
                    pass.set_vertex_buffer(slot, buffer.slice(u64::from(offset)..));
                }
            }
            VertexTables::Sides => {
                let (buffer, first) = self.sides;
                for slot in 0..2 {
                    let offset = first + u64::from(slot) * size_of::<SliceSide>() as u64;
                    pass.set_vertex_buffer(slot, buffer.slice(offset..));
                }
            }
            VertexTables::Other => {}
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the draws of runs in their file"
)]
impl GpuRenderer {
    pub(crate) fn open_arena(&mut self, record_hint: usize) -> usize {
        self.run_store.open_arena(record_hint)
    }

    // The records the open arena chunk holds so far.
    pub(crate) fn open_arena_records(&self) -> u32 {
        self.run_store.open_arena_records()
    }

    // The records the open arena chunk held at its last cut.
    pub(crate) fn cut_arena_records(&self) -> u32 {
        self.run_store.cut_arena_records()
    }

    pub(crate) fn arena_accepts(&self, chunk: usize, run: &RunDraw) -> bool {
        self.run_store.arena_accepts(chunk, run)
    }

    pub(crate) fn arena_accepts_solid(&self, chunk: usize) -> bool {
        self.run_store.arena_accepts_solid(chunk)
    }

    pub(crate) fn append_arena_solid(
        &mut self,
        chunk: usize,
        solid: &SolidFillDraw,
        (at, depth_skip): (ArenaPlacement, u32),
        clip: SegmentClip,
        (pipelines, mut depth_keys, oldest): (
            &mut PipelineDemand,
            Option<&mut PipelineDemand>,
            &mut dyn FnMut() -> usize,
        ),
    ) -> Appended {
        let placement = &solid.placement;
        let ablation = self.ablation.shape;
        let (viewport, depth, turns, snap) = (at.space.viewport, at.depth, at.turns, at.snap);
        let turn = viewport.transform;
        self.run_store.append_arena_solid(
            chunk,
            solid,
            (at.space.scale, turn, at.shift, depth_skip),
            &mut |segment| {
                let key = |depth| {
                    ShapePipelineKey::of_run(
                        segment,
                        placement,
                        RunTier::Arena,
                        ablation,
                        turns,
                        (depth, clip),
                        snap,
                    )
                };
                if let Some(keys) = depth_keys.as_deref_mut() {
                    keys.add(DemandedPaint::of(key(PassDepth::On), segment));
                }
                key(depth)
            },
            (pipelines, oldest),
        )
    }

    // Appends `window` of `run`'s records to the open arena chunk under `turn`,
    // `shift`, and `depth_skip`, recording needed pipelines in `pipelines`.
    // `clip` selects shader vs scissor clip testing (rounded clips stay in-shader).
    // `oldest` gives the oldest draw since the chunk's last cut that the run may
    // join.
    pub(crate) fn append_arena_run(
        &mut self,
        chunk: usize,
        run: &RunDraw,
        window: std::ops::Range<u32>,
        (at, depth_skip): (ArenaPlacement, u32),
        clip: SegmentClip,
        (pipelines, mut depth_keys, oldest): (
            &mut PipelineDemand,
            Option<&mut PipelineDemand>,
            &mut dyn FnMut() -> usize,
        ),
    ) -> Appended {
        let placement = &run.placement;
        let ablation = self.ablation.shape;
        let (viewport, depth, turns, snap) = (at.space.viewport, at.depth, at.turns, at.snap);
        let turn = viewport.transform;
        let shape_pipelines = &mut self.pipelines.shape_pipelines;
        self.run_store.append_arena(
            chunk,
            run,
            window,
            (at.space.scale, turn, at.shift, depth_skip),
            (
                |segment: &_| {
                    let key = |depth| {
                        ShapePipelineKey::of_run(
                            segment,
                            placement,
                            RunTier::Arena,
                            ablation,
                            turns,
                            (depth, clip),
                            snap,
                        )
                    };
                    if let Some(keys) = depth_keys.as_deref_mut() {
                        keys.add(DemandedPaint::of(key(PassDepth::On), segment));
                    }
                    key(depth)
                },
                |key| shape_pipelines.path_layout(key),
            ),
            (pipelines, oldest),
        )
    }

    // Moves the open chunk's draws since its last cut onto `out`, keeping
    // it open.
    pub(crate) fn cut_arena(&mut self, chunk: usize, out: &mut Vec<RunDrawCall>) {
        self.run_store.cut_arena(&self.device, chunk, out);
    }

    // Uploads the open chunk and moves its draws since its last cut onto
    // `out`.
    pub(crate) fn close_arena(&mut self, chunk: usize, out: &mut Vec<RunDrawCall>) {
        if let Some(fill) = self.run_store.close_arena(&self.device, chunk, out) {
            self.frame_stats.add_shape_fill(fill);
        }
    }

    // Lays out as fallback triangles a stored run's draws in `range` of
    // `draws` whose shape pipelines still compile.
    pub(crate) fn mesh_store_run(
        &self,
        run: &RunDraw,
        space: DrawSpace,
        range: std::ops::Range<usize>,
        draws: &[RunDrawCall],
        depth: PassDepth,
        meshes: &mut PassMeshes,
    ) {
        if !self.pipelines.draws_triangles(depth)
            || !self.pipelines.awaits_shape_pipeline(draws, range.clone())
        {
            return;
        }
        let tables = run.tables();
        let records = MeshRecords {
            bodies: tables.shapes.bodies(),
            curves: tables.shapes.curves(),
            brushes: tables.brushes(),
            stops: tables.stops(),
            sides: tables.shapes.sides(),
        };
        let placement = PlacementData::of(
            &run.placement,
            space.scale,
            space.viewport.transform,
            [0.0; 2],
        )
        .mesh();
        let target = space.viewport.mesh_target(depth);
        self.pipelines
            .mesh_unready(draws, range, records, &|_| Some(placement), target, meshes);
    }

    // Lays out as fallback triangles the arena draws in `range` of `draws`,
    // just cut or closed, whose shape pipelines still compile.
    pub(crate) fn mesh_arena_draws(
        &mut self,
        viewport: ViewportUniformParams,
        range: std::ops::Range<usize>,
        draws: &[RunDrawCall],
        depth: PassDepth,
        meshes: &mut PassMeshes,
    ) {
        if !self.pipelines.draws_triangles(depth)
            || !self.pipelines.awaits_shape_pipeline(draws, range.clone())
        {
            return;
        }
        let (records, placements) = self.run_store.arena_mesh_records();
        self.pipelines.mesh_unready(
            draws,
            range,
            records,
            &|body| {
                placements
                    .get(body.placement as usize)
                    .map(PlacementData::mesh)
            },
            viewport.mesh_target(depth),
            meshes,
        );
    }

    pub(crate) fn draw_run_calls(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        tables: &ArenaBinding<'_>,
        calls: RunCalls<'_>,
    ) -> Result<(), String> {
        let RunCalls {
            uniform_slot,
            draws,
            scissor,
            stage,
            meshes,
        } = calls;
        match stage {
            RunStage::Paint => {
                if draws.is_empty() {
                    return Ok(());
                }
                self.frame_stats.bump_shapes();
                self.record_run_draws(
                    pass,
                    tables,
                    uniform_slot,
                    scissor,
                    draws.iter().map(PlannedRunDraw::paint),
                    meshes,
                )
                .map(|_| ())
            }
            RunStage::Interiors => {
                let mut planned = iter_interior_run_draws(draws).peekable();
                if planned.peek().is_none() {
                    return Ok(());
                }
                let drawn =
                    self.record_run_draws(pass, tables, uniform_slot, scissor, planned, None)?;
                self.frame_stats
                    .shape_interior_draws
                    .set(self.frame_stats.shape_interior_draws.get() + drawn);
                Ok(())
            }
        }
    }

    // Readies `key` for a draw in a pass of `depth`. Gives what the draw waits
    // for when neither its pipeline nor the triangles that stand in are built.
    pub(super) fn ready_run_draw(
        &mut self,
        key: ShapePipelineKey,
        depth: PassDepth,
    ) -> Option<PendingPipeline> {
        let blend = MeshBlend::of(key.blend_mode);
        if self.pipelines.shape_pipelines.ensure(key) {
            self.pipelines.queue_mesh_stand_in(depth, blend);
        }
        let drawn = self.pipelines.shape_pipelines.can_draw(key)
            || (self.pipelines.draws_triangles(depth)
                && self.pipelines.mesh_pipeline(depth, blend).is_some());
        (!drawn).then(|| {
            self.pipelines
                .pending_run_draw((key, PathLayout::Sides), None)
        })
    }

    // Records `planned` against one batch's tables, uniform and scissor. A
    // draw whose pipeline still compiles draws its fallback triangles from
    // `meshes`, with the depth buffer or not, else it is left out.
    fn record_run_draws(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        tables: &ArenaBinding<'_>,
        uniform_slot: usize,
        scissor: (u32, u32, u32, u32),
        planned: impl Iterator<Item = PlannedRunDraw>,
        meshes: Option<(RunMeshes<'_>, PassDepth)>,
    ) -> Result<u32, String> {
        let (x, y, width, height) = scissor;
        pass.set_scissor_rect(x, y, width, height);
        self.viewport_uniforms.bind(pass, uniform_slot)?;
        pass.set_bind_group(1, tables.bind_group, &tables.offsets[2..]);
        let mut bound_class = None;
        let mut bound_tables = VertexTables::Other;
        let mut draw_count = 0u32;
        for (position, draw) in planned.enumerate() {
            draw_count += 1;
            let key = draw.key;
            let layout = draw.path_layout();
            let own = self.pipelines.shape_pipelines.get(key, layout);
            let Some((pipeline, fallback)) = own.filter(|_| draw.arc_trig == ArcTrig::Written)
            else {
                let trig = match draw.arc_trig {
                    ArcTrig::Written => None,
                    ArcTrig::Awaited => self.run_store.awaited_trig(),
                };
                let waiting = self.pipelines.pending_run_draw((key, layout), trig);
                let mesh = meshes.and_then(|(meshes, depth)| {
                    let range = meshes.ranges.get(position)?.clone()?;
                    let blend = MeshBlend::of(key.blend_mode);
                    Some((range, meshes, self.pipelines.mesh_pipeline(depth, blend)?))
                });
                let Some((range, meshes, mesh_pipeline)) = mesh else {
                    self.pipelines.note_placeholder(&self.frame_stats, waiting);
                    continue;
                };
                self.pipelines
                    .note_mesh_fallback(&self.frame_stats, waiting);
                pass.set_pipeline(mesh_pipeline);
                meshes.draw(pass, range);
                bound_class = None;
                bound_tables = VertexTables::Other;
                continue;
            };
            let (vertex_tables, instances) = match draw.instances {
                Instances::Records(records) => (VertexTables::Records, records),
                Instances::Sides(sides) => (VertexTables::Sides, sides.start..sides.end - 1),
            };
            if bound_tables != vertex_tables {
                tables.bind_vertices(pass, vertex_tables);
                bound_tables = vertex_tables;
            }
            if fallback {
                self.frame_stats
                    .shape_pipeline_fallback_draws
                    .set(self.frame_stats.shape_pipeline_fallback_draws.get() + 1);
            } else if !key.is_general() {
                self.frame_stats
                    .shape_specialized_draws
                    .set(self.frame_stats.shape_specialized_draws.get() + 1);
            }
            if bound_class != Some(draw.band_class) {
                pass.set_index_buffer(
                    self.run_store.strip_index_buffer(draw.band_class).slice(..),
                    wgpu::IndexFormat::Uint32,
                );
                bound_class = Some(draw.band_class);
            }
            pass.set_pipeline(pipeline);
            pass.draw_indexed(draw.indices, 0, instances);
        }
        self.frame_stats.add_draw_calls(draw_count);
        Ok(draw_count)
    }

    // Draws a stored-run batch, whose draws are its range of `draws`.
    pub(crate) fn draw_store_run(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        batch: &StoreRunBatch,
        draws: &[RunDrawCall],
        scissor: (u32, u32, u32, u32),
        stage: RunStage,
        meshes: Option<(RunMeshes<'_>, PassDepth)>,
    ) -> Result<(), String> {
        let calls = RunCalls {
            uniform_slot: batch.uniform_slot,
            draws: &draws[batch.draws.clone()],
            scissor,
            stage,
            meshes: meshes.map(|(meshes, depth)| (meshes.of(batch.draws.clone()), depth)),
        };
        self.draw_run_calls(pass, &batch.tables.binding(), calls)
    }

    pub(crate) fn draw_arena(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        chunk: usize,
        calls: RunCalls<'_>,
    ) -> Result<(), String> {
        self.draw_run_calls(pass, &self.run_store.arena_binding(chunk), calls)
    }
}
