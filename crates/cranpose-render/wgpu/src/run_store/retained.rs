// Retained-span arena staging (with plain-fill placement folding), zero-copy
// CPU subchunk extraction, deferred immutable GPU upload, and in-place
// demotion into ordinary frame-arena chunks on span rejection.

use cranpose_ui_graphics::{
    BrushRecord, FRAGMENT_KIND_FILL, GradientStopRecord, RecordLane, RecordSegment,
    ShapeRecordBody, ShapeRecordCurve,
};

use super::{PlacementData, RunDrawCall, RunStore};
use crate::{
    frame_graph::FrameCommandStats,
    geometry::SegmentTransform,
    retained_pass::{
        RetainedArenaSubchunk, RetainedPassCache, StagedSubchunkTables, upload_retained_subchunk,
    },
    run_geometry::ShapeFill,
    scene::RunDraw,
};

// CPU-staged arena tables moved out of `RunStore::staging` in O(1) while a
// retained span validates all remaining ops before allocating any GPU buffers.
pub(crate) struct StagedArenaSubchunk {
    bodies: Vec<ShapeRecordBody>,
    curves: Vec<ShapeRecordCurve>,
    brushes: Vec<BrushRecord>,
    stops: Vec<GradientStopRecord>,
    placements: Vec<PlacementData>,
    fill: ShapeFill,
    arcs: bool,
}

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

// Moves the open arena chunk's CPU tables out of `store.staging` in O(1)
// without creating any GPU buffers yet.
#[cold]
pub(crate) fn take_staged_arena(store: &mut RunStore, chunk: usize) -> Option<StagedArenaSubchunk> {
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
    store.staging.note_lens();
    let staged = StagedArenaSubchunk {
        bodies: std::mem::take(&mut store.staging.bodies),
        curves: std::mem::take(&mut store.staging.curves),
        brushes: std::mem::take(&mut store.staging.brushes),
        stops: std::mem::take(&mut store.staging.stops),
        placements: std::mem::take(&mut store.staging.placements),
        fill: store.staging.fill,
        arcs: store.staging.arcs,
    };
    store.staging.clear();
    Some(staged)
}

// Uploads a validated `StagedArenaSubchunk` into immutable retained GPU
// buffers and recycles its table capacities back into `store.staging`.
#[cold]
pub(crate) fn upload_staged_subchunk(
    store: &mut RunStore,
    device: &wgpu::Device,
    staged: StagedArenaSubchunk,
    draws: Vec<RunDrawCall>,
    cache: &mut RetainedPassCache,
) -> (RetainedArenaSubchunk, FrameCommandStats, Option<ShapeFill>) {
    let tables = StagedSubchunkTables {
        bodies: &staged.bodies,
        curves: &staged.curves,
        brushes: &staged.brushes,
        stops: &staged.stops,
        placements: &staged.placements,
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
    let fill = store.fill_stats.then_some(staged.fill);
    recycle_staged_arena(store, staged);
    (subchunk, stats, fill)
}

// Places a staged subchunk directly into the ordinary frame arena when a later
// op or pipeline rejects retained compilation, avoiding both discarded GPU
// buffers and re-preparation of earlier ops.
#[cold]
pub(crate) fn place_staged_as_ordinary(
    store: &mut RunStore,
    device: &wgpu::Device,
    staged: StagedArenaSubchunk,
) -> (usize, Option<ShapeFill>) {
    let chunk = store.arena.chunks.len();
    let placed = store.arena.place(
        device,
        &store.layout,
        [
            bytemuck::cast_slice(&staged.bodies),
            bytemuck::cast_slice(&staged.curves),
            bytemuck::cast_slice(&staged.brushes),
            bytemuck::cast_slice(&staged.stops),
            bytemuck::cast_slice(&staged.placements),
        ],
    );
    store.arena.generations[placed.generation].arcs |= staged.arcs;
    store.arena.chunks.push(placed);
    let fill = store.fill_stats.then_some(staged.fill);
    recycle_staged_arena(store, staged);
    (chunk, fill)
}

fn keep_larger<T>(dst: &mut Vec<T>, mut src: Vec<T>) {
    if src.capacity() > dst.capacity() {
        src.clear();
        *dst = src;
    }
}

fn recycle_staged_arena(store: &mut RunStore, staged: StagedArenaSubchunk) {
    debug_assert!(
        store.staging.is_empty(),
        "staging is empty while recycling a finished subchunk"
    );
    keep_larger(&mut store.staging.bodies, staged.bodies);
    keep_larger(&mut store.staging.curves, staged.curves);
    keep_larger(&mut store.staging.brushes, staged.brushes);
    keep_larger(&mut store.staging.stops, staged.stops);
    keep_larger(&mut store.staging.placements, staged.placements);
}
