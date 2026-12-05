// Retained-span arena staging (with plain-fill placement folding) and direct
// extraction into immutable retained GPU subchunks.

use cranpose_ui_graphics::{FRAGMENT_KIND_FILL, RecordLane, RecordSegment};

use super::{RunDrawCall, RunStore};
use crate::{
    frame_graph::FrameCommandStats,
    geometry::SegmentTransform,
    retained_pass::{
        RetainedArenaSubchunk, RetainedPassCache, StagedSubchunkTables, upload_retained_subchunk,
    },
    run_geometry::ShapeFill,
    scene::RunDraw,
};

// Monomorphizes `append_arena_inner::<true>` strictly for cold retained-span
// compilation so the hot `append_arena` (`::<false>`) keeps a single caller and
// zero plain-fold branching.
#[cold]
#[inline(never)]
pub(crate) fn append_retained_arena(
    store: &mut RunStore,
    chunk: usize,
    run: &RunDraw,
    window: std::ops::Range<u32>,
    at: (f32, SegmentTransform, [f32; 2], u32),
    key_for: impl FnMut(&RecordSegment) -> crate::render::ShapePipelineKey,
    pipelines: &mut crate::shape_pipelines::PipelineDemand,
) -> u32 {
    store.append_arena_inner::<true>(chunk, run, window, at, key_for, pipelines)
}

#[cold]
pub(super) fn can_fold_plain_run(run: &RunDraw, turn: SegmentTransform, shift: [f32; 2]) -> bool {
    let placement = &run.placement;
    if run.records == 0
        || placement.clip.is_some()
        || placement.alpha.to_bits() != 1.0f32.to_bits()
        || placement.color_filter.is_some()
        || placement.snap_anchor.is_some()
        || !turn.is_identity()
        || ((shift[0].to_bits() | shift[1].to_bits()) & 0x7fff_ffff) != 0
    {
        return false;
    }
    let tables = run.tables();
    let bodies = tables.shapes.bodies();
    let segments = &tables.segments[run.segments.start as usize..run.segments.end as usize];
    !segments.is_empty()
        && segments.iter().all(|segment| {
            segment.lane == RecordLane::Shapes
                && segment.kinds == (1u8 << FRAGMENT_KIND_FILL)
                && !segment.gradient
                && segment.brushes <= 1
                && bodies[segment.start as usize..(segment.start + segment.count) as usize]
                    .iter()
                    .all(|body| {
                        body.brush == 0
                            && ((body.rect[0].to_bits() | body.rect[1].to_bits()) & 0x7fff_ffff)
                                == 0
                    })
        })
}

pub(crate) fn take_retained_subchunk(
    store: &mut RunStore,
    device: &wgpu::Device,
    chunk: usize,
    draws: Vec<RunDrawCall>,
    cache: &mut RetainedPassCache,
) -> Option<(RetainedArenaSubchunk, FrameCommandStats, Option<ShapeFill>)> {
    debug_assert_eq!(
        chunk + 1,
        store.arena.chunks.len(),
        "only the open chunk closes"
    );
    store.arena.chunks.pop();
    if store.staging.is_empty() {
        store.staging.clear();
        return None;
    }
    let tables = StagedSubchunkTables {
        bodies: &store.staging.bodies,
        curves: &store.staging.curves,
        brushes: &store.staging.brushes,
        stops: &store.staging.stops,
        placements: &store.staging.placements,
    };
    let (subchunk, stats) = upload_retained_subchunk(
        device,
        &store.layout,
        (store.mode, store.upload, store.alignment),
        &store.empty_tables,
        cache,
        tables,
        draws,
    );
    let fill = store.fill_stats.then_some(store.staging.fill);
    store.staging.clear();
    Some((subchunk, stats, fill))
}
