// Retained-span arena staging (with plain-fill placement folding), zero-copy
// CPU subchunk extraction, deferred immutable GPU upload, and in-place
// demotion into ordinary frame-arena chunks on span rejection.

use cranpose_ui_graphics::{
    BrushRecord, FRAGMENT_KIND_FILL, FRAGMENT_KIND_STROKE, GradientStopRecord, RecordLane,
    ShapeRecordBody, ShapeRecordCurve, SliceSide,
};

use super::{ArenaUpload, PlacementData, RunDrawCall, RunStore};
use crate::{
    frame_graph::{FrameCommandRecorder, FrameCommandStats},
    geometry::SegmentTransform,
    retained_pass::{
        RetainedArenaSubchunk, RetainedPassCache, RetainedUploadTarget, StagedSubchunkTables,
        upload_retained_subchunk,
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
    sides: Vec<SliceSide>,
    fill: ShapeFill,
    arcs: bool,
}

const FOLDABLE_KINDS: u8 = (1u8 << FRAGMENT_KIND_FILL) | (1u8 << FRAGMENT_KIND_STROKE);

// Whether `run`'s translation (including any rigid scroll snap delta) can fold
// directly into each record's `rect[0..2]` so solid fills and unbanded strokes
// with matching clip/paint share one zero-offset `PlacementData` instead of
// uploading 160 B per run.
#[inline]
pub(super) fn can_fold_plain_run(run: &RunDraw, turn: SegmentTransform, shift: [f32; 2]) -> bool {
    if run.records == 0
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
                && (segment.kinds & !FOLDABLE_KINDS) == 0
                && !segment.gradient
                && segment.brushes <= 1
                && bodies[segment.start as usize..(segment.start + segment.count) as usize]
                    .iter()
                    .all(|body| body.brush == 0 && !body.is_banded() && !body.is_vertex_gradient())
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
    store.staging.lay_in_order();
    let staged = StagedArenaSubchunk {
        bodies: std::mem::take(&mut store.staging.bodies),
        curves: std::mem::take(&mut store.staging.curves),
        brushes: std::mem::take(&mut store.staging.brushes),
        stops: std::mem::take(&mut store.staging.stops),
        placements: std::mem::take(&mut store.staging.placements),
        sides: std::mem::take(&mut store.staging.sides),
        fill: store.staging.fill,
        arcs: store.staging.arcs,
    };
    store.staging.clear();
    Some(staged)
}

// Uploads a validated `StagedArenaSubchunk` into immutable retained GPU
// buffers and recycles its table capacities back into `store.staging`.
#[cold]
pub(crate) fn upload_staged_subchunk<C: FrameCommandRecorder>(
    store: &mut RunStore,
    device: &wgpu::Device,
    staged: StagedArenaSubchunk,
    draws: Vec<RunDrawCall>,
    cache: &mut RetainedPassCache,
    recorder: &mut C,
) -> (RetainedArenaSubchunk, FrameCommandStats, Option<ShapeFill>) {
    let tables = StagedSubchunkTables {
        bodies: &staged.bodies,
        curves: &staged.curves,
        brushes: &staged.brushes,
        stops: &staged.stops,
        placements: &staged.placements,
        sides: &staged.sides,
    };
    let (subchunk, stats) = upload_retained_subchunk(
        &RetainedUploadTarget {
            device,
            layout: &store.layout,
            mode: store.mode,
            upload: store.upload,
            alignment: store.alignment,
            empty_storage: &store.empty_tables,
        },
        cache,
        tables,
        draws,
        recorder,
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
    let whole = |len: usize| 0..u32::try_from(len).expect("a chunk's tables fit in u32");
    let placed = store.arena.place(
        device,
        &store.layout,
        &ArenaUpload {
            tables: [
                bytemuck::cast_slice(&staged.bodies),
                bytemuck::cast_slice(&staged.curves),
                bytemuck::cast_slice(&staged.brushes),
                bytemuck::cast_slice(&staged.stops),
                bytemuck::cast_slice(&staged.placements),
            ],
            records: std::slice::from_ref(&whole(staged.bodies.len())),
            sides: &staged.sides,
            side_order: std::slice::from_ref(&whole(staged.sides.len())),
        },
        0,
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
    keep_larger(&mut store.staging.sides, staged.sides);
}
