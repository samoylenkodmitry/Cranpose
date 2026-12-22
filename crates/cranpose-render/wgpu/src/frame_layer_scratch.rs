// Per-layer reusable scratch storage for `FrameExecutor::render_layer` and
// `flush_page`, eliminating per-frame heap allocations across steady-state
// foreground and backdrop shader passes.

use super::{
    Beneath, Blocker, DeviceRect, Event, Flush, FlushPart, FrameExecutor, LayerPass, Page,
    Resolved, composite_coverage, composite_z, draw_op_z, ensure_sorted_by_key, scene_surfaces,
    stage_plan, surface_sources,
};
use crate::{
    draw_pass::{PassSegment, ResolvedComposite, op_draw_bounds},
    frame_graph::FrameCommandRecorder,
    geometry::SegmentTransform,
    scene::DrawOp,
    scenes::SceneView,
};

#[derive(Default)]
pub(super) struct LayerFlushScratch {
    pub(super) release_composites: Vec<ResolvedComposite>,
    pub(super) release_drain: Vec<ResolvedComposite>,
    pub(super) release_ops: Vec<DrawOp>,
    pub(super) merged_ops: Vec<DrawOp>,
    pub(super) in_place_batch: Vec<usize>,
}

#[inline]
fn clear_if_non_empty<T>(items: &mut Vec<T>) {
    if !items.is_empty() {
        items.clear();
    }
}

impl LayerFlushScratch {
    pub(super) fn clear(&mut self) {
        clear_if_non_empty(&mut self.release_composites);
        clear_if_non_empty(&mut self.release_drain);
        clear_if_non_empty(&mut self.release_ops);
        clear_if_non_empty(&mut self.merged_ops);
        clear_if_non_empty(&mut self.in_place_batch);
    }
}

#[derive(Default)]
pub(super) struct LayerPassScratch {
    pub(super) drawn: Vec<ResolvedComposite>,
    pub(super) pending: Vec<ResolvedComposite>,
    pub(super) deferred: Vec<DrawOp>,
    pub(super) blockers: Vec<Blocker>,
    pub(super) excluded: Vec<(usize, usize)>,
    pub(super) resolved: Vec<Option<Resolved>>,
    pub(super) in_place: Vec<usize>,
    pub(super) meshes: Vec<scene_surfaces::PendingMesh>,
    pub(super) events: Vec<(usize, Event)>,
    pub(super) flush: LayerFlushScratch,
}

impl LayerPassScratch {
    pub(super) fn clear(&mut self) {
        clear_if_non_empty(&mut self.drawn);
        clear_if_non_empty(&mut self.pending);
        clear_if_non_empty(&mut self.deferred);
        clear_if_non_empty(&mut self.blockers);
        clear_if_non_empty(&mut self.excluded);
        clear_if_non_empty(&mut self.resolved);
        clear_if_non_empty(&mut self.in_place);
        clear_if_non_empty(&mut self.meshes);
        clear_if_non_empty(&mut self.events);
        self.flush.clear();
    }
}

pub(super) enum FlushedOps<'scene> {
    Borrowed(&'scene [DrawOp]),
    Merged,
    Released,
}

impl<'scene> FlushedOps<'scene> {
    pub(super) fn as_slice<'a>(
        &'a self,
        merged: &'a [DrawOp],
        released: &'a [DrawOp],
    ) -> &'a [DrawOp]
    where
        'scene: 'a,
    {
        match self {
            Self::Borrowed(ops) => ops,
            Self::Merged => merged,
            Self::Released => released,
        }
    }
}

pub(super) fn blocked_coverage(holes: &mut Vec<Blocker>, z: usize, coverage: DeviceRect) -> bool {
    let blocked = holes
        .iter()
        .filter(|hole| hole.z < z)
        .find_map(|hole| hole.rect.intersect(coverage).map(|part| part == coverage));
    let Some(fully_covered) = blocked else {
        return false;
    };
    if !fully_covered {
        holes.push(Blocker { z, rect: coverage });
    }
    true
}

fn release_op(
    op: DrawOp,
    scene: SceneView<'_>,
    scale: f32,
    holes: &mut Vec<Blocker>,
    deferred: &mut Vec<DrawOp>,
    now_ops: &mut Vec<DrawOp>,
) {
    let blocked = op_draw_bounds(scene, op, scale).is_some_and(|bounds| {
        blocked_coverage(holes, op.z_index(), DeviceRect::from_logical(bounds, scale))
    });
    if blocked {
        deferred.push(op);
    } else {
        now_ops.push(op);
    }
}

fn ops_below_into<'scene>(
    scene_ops: &'scene [DrawOp],
    drawn_z: usize,
    z: usize,
    excluded: &[(usize, usize)],
    deferred: &mut Vec<DrawOp>,
    merged: &mut Vec<DrawOp>,
) -> FlushedOps<'scene> {
    let range = if drawn_z >= z || scene_ops.is_empty() {
        &scene_ops[0..0]
    } else {
        let start = scene_ops.partition_point(|op| op.z_index() < drawn_z);
        let end = scene_ops.partition_point(|op| op.z_index() < z);
        &scene_ops[start..end]
    };
    let deferred_end = deferred.partition_point(|op| op.z_index() < z);
    if excluded.is_empty() && deferred_end == 0 {
        return FlushedOps::Borrowed(range);
    }
    merged.clear();
    if excluded.is_empty() {
        merged.extend_from_slice(range);
    } else {
        merged.extend(range.iter().copied().filter(|op| {
            !excluded
                .iter()
                .any(|(from, to)| op.z_index() >= *from && op.z_index() < *to)
        }));
    }
    if deferred_end > 0 {
        merged.extend(deferred.drain(..deferred_end));
        ensure_sorted_by_key(merged, draw_op_z);
    }
    FlushedOps::Merged
}

fn drain_in_place_below(pass: &mut LayerPass<'_>, z: usize, out: &mut Vec<usize>) {
    if pass.in_place.is_empty() {
        return;
    }
    let in_place_end = pass
        .in_place
        .partition_point(|&index| pass.layer.children()[index].z_index < z);
    if in_place_end > 0 {
        out.extend(pass.in_place.drain(..in_place_end));
    }
}

fn release_unblocked_composites(
    pass: &mut LayerPass<'_>,
    end: usize,
    out: &mut Vec<ResolvedComposite>,
) {
    if end > 0 {
        if end == pass.pending.len() {
            std::mem::swap(out, pass.pending);
            out.retain(|composite| composite_coverage(composite).is_some());
        } else {
            out.extend(
                pass.pending
                    .drain(..end)
                    .filter(|composite| composite_coverage(composite).is_some()),
            );
        }
        ensure_sorted_by_key(out, composite_z);
    }
    if !pass.deferred.is_empty() {
        ensure_sorted_by_key(pass.deferred, draw_op_z);
    }
}

pub(super) fn prepare_flush<'scene>(
    pass: &mut LayerPass<'scene>,
    z: usize,
    scratch: &mut LayerFlushScratch,
) -> FlushedOps<'scene> {
    scratch.clear();
    let ops_src = ops_below_into(
        pass.layer.draw_ops(),
        pass.drawn_z,
        z,
        pass.excluded,
        pass.deferred,
        &mut scratch.merged_ops,
    );
    let end = if pass.pending.is_empty() {
        0
    } else {
        ensure_sorted_by_key(pass.pending, composite_z);
        pass.pending.partition_point(|c| c.z_index < z)
    };
    drain_in_place_below(pass, z, &mut scratch.in_place_batch);
    if pass.blockers.is_empty() {
        release_unblocked_composites(pass, end, &mut scratch.release_composites);
        return ops_src;
    }
    hold_behind_blockers(pass, &ops_src, end, scratch);
    FlushedOps::Released
}

// Releases the ops and the first `end` pending composites that no blocker of
// `pass` covers, and defers the others. Out of line: only a page whose
// backdrops wait has blockers.
#[inline(never)]
fn hold_behind_blockers(
    pass: &mut LayerPass<'_>,
    ops_src: &FlushedOps<'_>,
    end: usize,
    scratch: &mut LayerFlushScratch,
) {
    scratch.release_drain.extend(pass.pending.drain(..end));
    let (scene, scale) = (pass.layer, pass.scale);
    let blocker_count = pass.blockers.len();
    let input_ops: &[DrawOp] = match ops_src {
        FlushedOps::Borrowed(ops) => ops,
        FlushedOps::Merged => &scratch.merged_ops,
        FlushedOps::Released => unreachable!("prepare_flush has not released yet"),
    };
    let mut ops = input_ops.iter().copied().peekable();
    let mut composites = scratch.release_drain.drain(..).peekable();
    loop {
        let take_composite = match (composites.peek(), ops.peek()) {
            (None, None) => break,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(composite), Some(op)) => composite.z_index <= op.z_index(),
        };
        if take_composite {
            if let Some(composite) = composites.next() {
                stage_plan::release_split_composite(
                    composite,
                    pass.page.offset,
                    blocker_count,
                    pass.blockers,
                    &mut scratch.release_composites,
                    pass.pending,
                );
            }
        } else if let Some(op) = ops.next() {
            release_op(
                op,
                scene,
                scale,
                pass.blockers,
                pass.deferred,
                &mut scratch.release_ops,
            );
        }
    }
    pass.blockers.truncate(blocker_count);
    ensure_sorted_by_key(pass.deferred, draw_op_z);
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "layer scratch pooling in its file"
)]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    pub(super) fn take_layer_scratch(&mut self, layer: SceneView<'_>) -> Box<LayerPassScratch> {
        let expected = layer.children().len()
            + layer.backdrop_layers().len()
            + layer.effect_layers().len()
            + layer.shadow_draws().len();
        let mut scratch = self
            .renderer
            .stage_side_scratch
            .layer_scratch
            .pop()
            .unwrap_or_default();
        if expected > scratch.drawn.capacity() {
            scratch.drawn.reserve(expected);
        }
        if expected > scratch.pending.capacity() {
            scratch.pending.reserve(expected);
        }
        if expected > scratch.flush.release_composites.capacity() {
            scratch.flush.release_composites.reserve(expected);
        }
        scratch
    }

    pub(super) fn return_layer_scratch(&mut self, mut scratch: Box<LayerPassScratch>) {
        scratch.clear();
        self.renderer.stage_side_scratch.layer_scratch.push(scratch);
    }
}

pub(super) fn open_layer_pass<'a>(
    scratch: &'a mut LayerPassScratch,
    (layer, page, scale, beneath, load_op, blur_batch): (
        SceneView<'a>,
        Page,
        f32,
        &'a Beneath<'a>,
        wgpu::LoadOp<wgpu::Color>,
        &'a mut surface_sources::BlurBatchScratch,
    ),
) -> (LayerPass<'a>, &'a mut Vec<(usize, Event)>) {
    let LayerPassScratch {
        drawn,
        pending,
        deferred,
        blockers,
        excluded,
        resolved,
        in_place,
        meshes,
        events,
        flush,
    } = scratch;
    (
        LayerPass {
            layer,
            page,
            scale,
            beneath,
            drawn,
            pending,
            deferred,
            blockers,
            excluded,
            start_z: 0,
            drawn_z: 0,
            load_op: Some(load_op),
            segments: 0,
            resolved,
            in_place_allowed: !layer.contains_backdrop() && layer.effect_layers().is_empty(),
            blur_batch,
            in_place,
            meshes,
            flush: Some(flush),
        },
        events,
    )
}

pub(super) fn page_only_segments<'a>(
    scene: SceneView<'a>,
    flush: &Flush<'a>,
    offset: [f32; 2],
    scale: f32,
) -> smallvec::SmallVec<[PassSegment<'a>; 4]> {
    let mut single = smallvec::SmallVec::new();
    if !flush.ops.is_empty() || !flush.composites.is_empty() {
        single.push(PassSegment {
            scene,
            ops: flush.ops,
            composites: flush.composites,
            offset,
            scissor: None,
            first_run_window: flush.first_run_window.clone(),
            transform: SegmentTransform::IDENTITY,
            scale,
        });
    }
    single
}

pub(super) fn flush_segments<'a>(
    scene: SceneView<'a>,
    parts: &[FlushPart<'a>],
    flush: &Flush<'a>,
    offset: [f32; 2],
    scale: f32,
) -> smallvec::SmallVec<[PassSegment<'a>; 4]> {
    parts
        .iter()
        .map(|part| match part {
            FlushPart::Page { ops, composites } => PassSegment {
                scene,
                ops: &flush.ops[ops.clone()],
                composites: &flush.composites[composites.clone()],
                offset,
                scissor: None,
                first_run_window: (ops.start == 0)
                    .then(|| flush.first_run_window.clone())
                    .flatten(),
                transform: SegmentTransform::IDENTITY,
                scale,
            },
            FlushPart::InPlace {
                scene,
                ops,
                transform,
                scale,
                scissor,
            } => PassSegment {
                scene: *scene,
                ops,
                composites: &[],
                offset,
                scissor: *scissor,
                first_run_window: None,
                transform: *transform,
                scale: *scale,
            },
        })
        .collect()
}
