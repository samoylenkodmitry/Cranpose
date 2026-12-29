use std::sync::Arc;

use cranpose_core::collections::map::{Entry, HashMap};
use cranpose_render_common::graph::DrawCommandId;
use cranpose_ui_graphics::{
    ARC_BUCKETS, BrushRecord, FRAGMENT_KIND_ARC, GradientStopRecord, OCCLUDER_MIN_AREA, RecordLane,
    RecordSegment, ShapeRecordBody, ShapeRecordCurve, SliceSide, band_class_segments,
};

use crate::{
    arc_trig_fill::ArcTrigFill,
    frame_graph::{
        FrameCommandRecorder, FrameCommandStats, MAX_POOLED_GENERATIONS, MapRequests, MappedPool,
        UploadMode, UploadPlacement, align_u64_to, place_upload,
    },
    geometry::SegmentTransform,
    idle_pool::IDLE_FRAMES,
    run_geometry::ShapeFill,
    scene::{RunDraw, SolidFillDraw},
    shape_pipelines::PipelineDemand,
};

pub(crate) const BRUSH_CHUNK: usize = 256;
pub(crate) const STOP_CHUNK: usize = 256;
pub(crate) const PLACEMENT_CHUNK: usize = 64; // 10 KB of a WebGL 2 block's sure 16 KB

// Large runs whose recording settles across frames keep retained GPU buffers;
// smaller or newly changing runs stay in the frame arena to share a draw.
const STORE_RUN_MIN_WEIGHT: usize = 64;
const STORE_IDLE_FRAMES: u64 = 120;
const STORES_RUNS: bool = cfg!(not(target_arch = "wasm32"));
const INITIAL_ARENA_RECORDS: usize = 1024;
const INITIAL_BRUSHES: usize = 64;
const INITIAL_STOPS: usize = 128;
const INITIAL_PLACEMENTS: usize = 64;

mod arena_generation;
mod arena_staging;
mod arena_tables;
mod arena_upload;
mod draw_call;
mod empty_tables;
mod occlusion_cut;
mod paint;
#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
mod parallel_solids;
mod path_row;
mod placement_data;
mod record_frame;
mod record_order;
pub(crate) mod retained;
mod run_buffer_mode;
mod seen;
mod strip_index_buffer;
mod table_update;
mod table_version;
pub(crate) use empty_tables::EmptyRunTables;
#[cfg(test)]
#[path = "../tests/unit/uniform_placement_chunks.rs"]
mod uniform_placement_chunks;
use arena_generation::ArenaGeneration;
use arena_staging::{ArenaStaging, FillTracking, SolidOcclusion};
use arena_tables::ArenaTables;
use arena_upload::ArenaUpload;
#[cfg(test)]
use draw_call::JOINED_PLAIN_RECORDS;
pub(crate) use draw_call::{ArcTrig, PathLayout, RunDrawCall, window_draws};
use draw_call::{DrawnSegment, stored_sides};
use paint::{PaintKey, painted_stops};
#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
pub(crate) use parallel_solids::{SolidBatchPaint, SolidSlice};
use placement_data::FoldedPlacement;
pub(crate) use placement_data::PlacementData;
pub(crate) use run_buffer_mode::RunBufferMode;
use seen::{Candidates, Seen, TablesChange};
use strip_index_buffer::StripIndexBuffer;
use table_update::TableUpdate;
use table_version::{
    CapacityGrowth, StoreContext, TableVersion, Writes, stored_needs, write_version,
};

const TABLE_COUNT: usize = 3;
const BUFFER_COUNT: usize = 5;
const BODY_BUFFER: usize = 0;
const CURVE_BUFFER: usize = 1;
const BRUSH_BUFFER: usize = 2;
const STOP_BUFFER: usize = 3;
const PLACEMENT_BUFFER: usize = 4;

/// Bytes compared at a time when a stored run's tables change, so the
/// arena whose ball moved re-uploads the ball's chunk, not the arena.
/// Every element size divides it or is divided by it, so a chunk edge is
/// an element edge and a copy-aligned offset.
const UPLOAD_CHUNK_BYTES: usize = 4096;

const ELEMENT_SIZES: [usize; BUFFER_COUNT] = [
    size_of::<ShapeRecordBody>(),
    size_of::<ShapeRecordCurve>(),
    size_of::<BrushRecord>(),
    size_of::<GradientStopRecord>(),
    size_of::<PlacementData>(),
];
const LABELS: [&str; BUFFER_COUNT] = [
    "Run Record Bodies",
    "Run Record Curves",
    "Run Brushes",
    "Run Gradient Stops",
    "Run Placements",
];

// The tables a stored run keeps: its record bodies and curves, brushes,
// stops and the sides of its paths. The store tier reads its placement from
// its uniform.
const STORED_TABLES: usize = 5;
const SIDE_TABLE: usize = 4;
const STORED_SIZES: [usize; STORED_TABLES] = [
    ELEMENT_SIZES[BODY_BUFFER],
    ELEMENT_SIZES[CURVE_BUFFER],
    ELEMENT_SIZES[BRUSH_BUFFER],
    ELEMENT_SIZES[STOP_BUFFER],
    size_of::<SliceSide>(),
];

/// The most versions a stored run keeps besides the one its draws bind.
const MAX_SPARE_VERSIONS: usize = 3;

/// The tables one stored-run batch binds: the version that was current
/// when the batch was prepared, so a later rewrite in the same frame goes
/// to another version and leaves this one as the batch's draws read it.
pub(crate) struct StoredTables {
    buffer: wgpu::Buffer,
    records: [u32; 2],
    sides: u64,
    // Where the bodies and the curves begin behind the brushes, in vectors.
    pub(crate) record_columns: [f32; 2],
    bind_group: wgpu::BindGroup,
}

impl StoredTables {
    pub(crate) fn binding(&self) -> ArenaBinding<'_> {
        ArenaBinding {
            records: [&self.buffer, &self.buffer],
            sides: (&self.buffer, self.sides),
            bind_group: &self.bind_group,
            offsets: [self.records[0], self.records[1], 0, 0, 0],
        }
    }
}

/// The usage of an arena table, short of how the CPU writes it.
fn buffer_usage(mode: RunBufferMode, index: usize) -> wgpu::BufferUsages {
    if index == BODY_BUFFER || index == CURVE_BUFFER {
        if mode.trig_fill.is_some() {
            wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE
        } else {
            wgpu::BufferUsages::VERTEX
        }
    } else if index == BRUSH_BUFFER {
        // The sides of the chunk's paths stand behind its brushes.
        mode.usage() | wgpu::BufferUsages::VERTEX
    } else {
        mode.usage()
    }
}

// Every read of the fill goes through the mode, whose enum has no variant for
// a page: its build then holds no code of the fill.
fn active_fill(mode: RunBufferMode, fill: Option<&ArcTrigFill>) -> Option<&ArcTrigFill> {
    mode.trig_fill
        .map(|_| fill.expect("a store whose mode fills arc trig rows was handed its fill"))
}

pub(crate) fn segment_holds_arcs(segment: &RecordSegment) -> bool {
    segment.lane == RecordLane::Shapes && segment.kinds & (1 << FRAGMENT_KIND_ARC) != 0
}

/// A recording's tables resident on the GPU, keyed by its command.
///
/// In the copied mode the run keeps one version and copies what changes
/// into it, ordered between the passes that read it. In the mapped mode the
/// CPU writes a version the GPU no longer reads: a change goes to a spare
/// whose map completed once the frames that drew it finished, or to a new
/// one, which takes the chunks changed since the update it holds; the
/// version it replaces waits for its own map. A frame never writes a
/// version that frame or one in flight reads.
pub(crate) struct StoredRun {
    tables: TableVersion,
    spares: Option<MappedPool<TableVersion>>,
    /// The mapped mode's update that last changed each chunk of each table.
    stamps: [Vec<u64>; STORED_TABLES],
    update: u64,
    last_changed_frame: u64,
    recorder: Arc<cranpose_ui_graphics::ShapeRecorder>,
    seen: Seen,
    paint: PaintKey,
    fill: Option<ShapeFill>,
    fill_scale_bits: u32,
    fill_offset_bits: [u32; 2],
    fill_window: [u32; 4],
    last_used_frame: u64,
}

impl StoredRun {
    fn new(
        context: &StoreContext<'_>,
        recorder: &mut impl FrameCommandRecorder,
        run: &RunDraw,
        paint: PaintKey,
        frame: u64,
        scratch_stops: &mut Vec<GradientStopRecord>,
    ) -> (Self, FrameCommandStats) {
        let tables = run.tables();
        painted_stops(tables.stops(), &run.placement, scratch_stops);
        let update = TableUpdate {
            previous: tables,
            tables,
            painted_stops: scratch_stops,
            stops_changed: true,
        };
        let mut version = TableVersion::new(context, stored_needs(tables), CapacityGrowth::Exact);
        let stats = write_version(context, recorder, &mut version, &update, Writes::Whole);
        version.held = 1;
        let stamps = std::array::from_fn(|table| match context.upload {
            UploadMode::Copied => Vec::new(),
            UploadMode::Mapped(_) => {
                vec![1; update.bytes(table).len().div_ceil(UPLOAD_CHUNK_BYTES)]
            }
        });
        let stored = Self {
            tables: version,
            spares: context.upload.pool(),
            stamps,
            update: 1,
            last_changed_frame: frame,
            recorder: Arc::clone(&run.recorder),
            seen: Seen::of(run, frame),
            paint,
            fill: None,
            fill_scale_bits: 0,
            fill_offset_bits: [0; 2],
            fill_window: [0; 4],
            last_used_frame: frame,
        };
        (stored, stats)
    }

    fn bytes(&self) -> usize {
        let spares = self.spares.iter().flat_map(MappedPool::iter);
        self.tables.bytes() + spares.map(TableVersion::bytes).sum::<usize>()
    }

    /// Notes in the stamps the chunks `update` changes and says whether
    /// it changes any.
    fn stamp_changes(&mut self, update: &TableUpdate<'_>) -> bool {
        let stamp = self.update + 1;
        let mut changed = false;
        for (table, stamps) in self.stamps.iter_mut().enumerate() {
            let chunks = update.bytes(table).len().div_ceil(UPLOAD_CHUNK_BYTES);
            changed |= chunks > stamps.len();
            stamps.resize(chunks, stamp);
            update.changes(table, |range| {
                changed = true;
                let chunks =
                    range.start / UPLOAD_CHUNK_BYTES..range.end.div_ceil(UPLOAD_CHUNK_BYTES);
                for chunk in &mut stamps[chunks] {
                    *chunk = stamp;
                }
            });
        }
        changed
    }

    /// Brings the run's tables to `update`, in place in the copied mode and
    /// in another version in the mapped mode.
    fn write(
        &mut self,
        context: &StoreContext<'_>,
        recorder: &mut impl FrameCommandRecorder,
        update: &TableUpdate<'_>,
        requests: &mut MapRequests,
    ) -> FrameCommandStats {
        let needed = stored_needs(update.tables);
        if !context.upload.is_mapped() {
            let writes = if self.tables.holds(needed) {
                Writes::Changed
            } else {
                self.tables = TableVersion::new(context, needed, CapacityGrowth::Headroom);
                Writes::Whole
            };
            return write_version(context, recorder, &mut self.tables, update, writes);
        }
        if !self.stamp_changes(update) {
            return FrameCommandStats::default();
        }
        self.update += 1;
        let Some(spares) = &mut self.spares else {
            return FrameCommandStats::default();
        };
        let mut version = match spares.take(context.device, Vec::pop) {
            Some(spare) if spare.holds(needed) => spare,
            _ => {
                if spares.len() >= MAX_SPARE_VERSIONS {
                    spares.drop_oldest_mapping();
                }
                TableVersion::new(context, needed, CapacityGrowth::Exact)
            }
        };
        let writes = match version.held {
            0 => Writes::Whole,
            held => Writes::Since(&self.stamps, held),
        };
        let stats = write_version(context, recorder, &mut version, update, writes);
        version.held = self.update;
        let replaced = std::mem::replace(&mut self.tables, version);
        spares.recycle(replaced, requests);
        stats
    }

    fn fill_for(
        &mut self,
        run: &RunDraw,
        root_scale: f32,
        window: &std::ops::Range<u32>,
        draws: &[RunDrawCall],
    ) -> ShapeFill {
        let offset_bits = [
            run.placement.offset.x.to_bits(),
            run.placement.offset.y.to_bits(),
        ];
        let fill_window = [
            run.segments.start,
            run.segments.end,
            window.start,
            window.end,
        ];
        if self.fill_scale_bits != root_scale.to_bits()
            || self.fill_offset_bits != offset_bits
            || self.fill_window != fill_window
        {
            self.fill = None;
            self.fill_scale_bits = root_scale.to_bits();
            self.fill_offset_bits = offset_bits;
            self.fill_window = fill_window;
        }
        *self.fill.get_or_insert_with(|| {
            ShapeFill::of_draws(
                run.tables(),
                run.placement.offset,
                root_scale,
                draws.iter().map(|draw| {
                    (
                        draw.records.clone(),
                        Some(band_class_segments(draw.band_class)),
                    )
                }),
            )
        })
    }
}

/// Where one closed chunk's tables sit: the frame's generation of arena
/// buffers and the chunk's dynamic offset into each table.
#[derive(Clone, Copy, Default)]
struct ArenaChunk {
    generation: usize,
    offsets: [u32; BUFFER_COUNT],
    // Where the sides of its paths begin in the buffer of its brushes.
    sides: u64,
}

/// The tables a chunk's draws bind.
pub(crate) struct ArenaBinding<'a> {
    pub(crate) records: [&'a wgpu::Buffer; 2],
    // The sides of its paths: their buffer and where they begin there.
    pub(crate) sides: (&'a wgpu::Buffer, u64),
    pub(crate) bind_group: &'a wgpu::BindGroup,
    pub(crate) offsets: [u32; BUFFER_COUNT],
}

/// The GPU home of every run: retained tables per command, and the
/// per-pass arena chunks small runs are copied into.
pub(crate) struct RunStore {
    mode: RunBufferMode,
    upload: UploadMode,
    alignment: u64,
    layout: wgpu::BindGroupLayout,
    stored: HashMap<DrawCommandId, StoredRun>,
    candidates: Candidates,
    empty_tables: EmptyRunTables,
    pub(crate) arena: ArenaTables,
    staging: ArenaStaging,
    open_record_hint: usize,
    scratch_stops: Vec<GradientStopRecord>,
    strip_indices: [StripIndexBuffer; ARC_BUCKETS],
    frame: u64,
    fill_stats: bool,
    trig_fill: Option<ArcTrigFill>,
    // Replaced stored-run tables, mapped again once the frame submits.
    requests: MapRequests,
}

impl RunStore {
    pub(crate) fn new(device: &wgpu::Device, mode: RunBufferMode, upload: UploadMode) -> Self {
        let binding = |index: u32| wgpu::BindGroupLayoutEntry {
            binding: index,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: mode.binding_type(),
                has_dynamic_offset: true,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Run Tables Bind Group Layout"),
            entries: &[binding(1), binding(2), binding(3)],
        });
        let limits = device.limits();
        let alignment = u64::from(if mode.storage {
            limits.min_storage_buffer_offset_alignment
        } else {
            limits.min_uniform_buffer_offset_alignment
        })
        .max(wgpu::COPY_BUFFER_ALIGNMENT);
        let alignment = upload.alignment(alignment);
        Self {
            mode,
            upload,
            alignment,
            layout,
            stored: HashMap::default(),
            candidates: Candidates::default(),
            empty_tables: EmptyRunTables::new(device, mode, upload),
            arena: ArenaTables::new(
                mode,
                upload,
                alignment,
                limits.max_storage_buffer_binding_size,
            ),
            staging: ArenaStaging::default(),
            open_record_hint: 0,
            fill_stats: false,
            scratch_stops: Vec::new(),
            strip_indices: Default::default(),
            frame: 0,
            trig_fill: None,
            requests: MapRequests::default(),
        }
    }

    pub(crate) fn attach_trig_fill(&mut self, fill: ArcTrigFill) {
        debug_assert!(
            self.mode.trig_fill.is_some(),
            "only a filling mode runs the arc trig fill"
        );
        self.trig_fill = Some(fill);
    }

    pub(crate) fn fill_arena_trig(
        &mut self,
        device: &wgpu::Device,
        recorder: &mut impl FrameCommandRecorder,
    ) {
        if let Some(fill) = active_fill(self.mode, self.trig_fill.as_ref())
            && !fill.compiling()
        {
            self.arena.fill_trig(device, recorder, fill);
        }
    }

    // The trig fill's build, once an arc of this frame waits for it.
    pub(crate) fn awaited_trig(
        &self,
    ) -> Option<crate::lazy_resource::Pending<wgpu::ComputePipeline>> {
        active_fill(self.mode, self.trig_fill.as_ref())?.awaited()
    }

    /// The index buffer draws at band class `class` instance over; every
    /// draw's was created when the draw was recorded.
    pub(crate) fn strip_index_buffer(&self, class: u8) -> &wgpu::Buffer {
        self.strip_indices[class as usize]
            .buffer
            .as_ref()
            .expect("a draw's strip index buffer was created when the draw was recorded")
    }

    fn ensure_strip_indices(&mut self, device: &wgpu::Device, draws: &[RunDrawCall]) {
        for draw in draws {
            let class = draw.band_class;
            self.strip_indices[class as usize].ensure(
                device,
                self.upload,
                band_class_segments(class),
            );
        }
    }

    /// Appends the draws one stored run takes to `out`: its segments in
    /// record order, one draw for each run of them a single pipeline draws.
    pub(crate) fn stored_run_draws(
        &mut self,
        device: &wgpu::Device,
        run: &RunDraw,
        key_for: &mut dyn FnMut(&RecordSegment) -> crate::render::ShapePipelineKey,
        out: &mut Vec<RunDrawCall>,
    ) {
        let start = out.len();
        for segment in run.segment_records() {
            let key = key_for(segment);
            let records = segment.start..segment.start + segment.count;
            let drawn = DrawnSegment {
                key,
                band_class: if self.mode.storage {
                    segment.band_class
                } else {
                    0
                },
                sides: stored_sides(run, key, &records),
                records,
                occluders: segment.occluders,
                kinds: segment.kinds,
                arc_trig: ArcTrig::of(self.mode, self.trig_fill.as_ref(), segment),
            };
            if !out[start..]
                .last_mut()
                .is_some_and(|last| last.absorb(&drawn).is_some())
            {
                out.push(RunDrawCall::new(&drawn, None));
            }
        }
        self.ensure_strip_indices(device, &out[start..]);
    }

    pub(crate) fn mode(&self) -> RunBufferMode {
        self.mode
    }

    pub(crate) fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    pub(crate) fn invalidate_uploads(&mut self) {
        self.stored.clear();
        self.arena.reset();
    }

    pub(crate) fn begin_frame(&mut self, fill_stats: bool) {
        self.fill_stats = fill_stats;
        if self.mode.trig_fill.is_some()
            && let Some(fill) = &mut self.trig_fill
        {
            fill.begin_frame();
        }
        self.frame += 1;
        self.candidates.prune(self.frame);
        self.arena.chunks.clear();
        self.open_record_hint = 0;
        let frame = self.frame;
        self.stored.retain(|_, run| {
            if frame - run.last_changed_frame > IDLE_FRAMES
                && let Some(spares) = &mut run.spares
            {
                spares.clear();
            }
            frame - run.last_used_frame <= STORE_IDLE_FRAMES
        });
    }

    pub(crate) fn finish_frame(&mut self) {
        self.arena.reset();
        self.staging.end_frame();
    }

    // Asks the frame's replaced tables back once the frame is submitted.
    pub(crate) fn recall(&mut self) {
        self.requests.recall();
        self.arena.requests.recall();
    }

    pub(crate) fn stage_pending(
        &mut self,
        device: &wgpu::Device,
        recorder: &mut impl FrameCommandRecorder,
    ) -> FrameCommandStats {
        self.arena.stage_pending(device, recorder)
    }

    pub(crate) fn stored_count(&self) -> usize {
        self.stored.len()
    }

    pub(crate) fn stored_bytes(&self) -> usize {
        self.stored.values().map(StoredRun::bytes).sum()
    }

    pub(crate) fn arena_staging_bytes(&self) -> usize {
        self.staging.heap_bytes()
            + self
                .arena
                .generations
                .iter()
                .flat_map(|generation| generation.staged.iter())
                .map(Vec::capacity)
                .sum::<usize>()
    }

    pub(crate) fn arena_binding(&self, chunk: usize) -> ArenaBinding<'_> {
        let chunk = self.arena.chunks[chunk];
        let generation = &self.arena.generations[chunk.generation];
        ArenaBinding {
            records: [
                &generation.buffers[BODY_BUFFER],
                &generation.buffers[CURVE_BUFFER],
            ],
            sides: (&generation.buffers[BRUSH_BUFFER], chunk.sides),
            bind_group: &generation.bind_group,
            offsets: chunk.offsets,
        }
    }

    pub(crate) fn upload_stored(
        &mut self,
        device: &wgpu::Device,
        recorder: &mut impl FrameCommandRecorder,
        run: &RunDraw,
        root_scale: f32,
        window: &std::ops::Range<u32>,
        draws: &[RunDrawCall],
    ) -> (FrameCommandStats, Option<ShapeFill>, StoredTables) {
        let command = run.command().expect("a stored run has a command");
        let paint = PaintKey::of(&run.placement);
        let frame = self.frame;
        let fill_stats = self.fill_stats;
        let context = StoreContext {
            device,
            layout: &self.layout,
            upload: self.upload,
            empty: &self.empty_tables,
            alignment: self.alignment,
            trig_fill: active_fill(self.mode, self.trig_fill.as_ref()),
        };
        let tables = run.tables();
        let scratch_stops = &mut self.scratch_stops;
        let (entry, stats) = match self.stored.entry(command) {
            Entry::Occupied(entry) => {
                let entry = entry.into_mut();
                let (mut stats, mut change) = (FrameCommandStats::default(), TablesChange::Little);
                if !Arc::ptr_eq(&entry.recorder, &run.recorder) || entry.paint != paint {
                    let previous_recorder =
                        std::mem::replace(&mut entry.recorder, Arc::clone(&run.recorder));
                    let previous = previous_recorder.tables();
                    let stops_changed = entry.paint != paint || previous.stops() != tables.stops();
                    painted_stops(tables.stops(), &run.placement, scratch_stops);
                    let update = TableUpdate {
                        previous,
                        tables,
                        painted_stops: scratch_stops,
                        stops_changed,
                    };
                    stats = entry.write(&context, recorder, &update, &mut self.requests);
                    change = update.change(stats.upload_bytes);
                    if fill_stats && previous.segments != tables.segments {
                        entry.fill = None;
                    }
                    if stats.upload_bytes > 0 || stops_changed {
                        entry.fill = None;
                        entry.last_changed_frame = frame;
                    }
                    entry.paint = paint;
                }
                entry.seen.note(run, frame, change);
                (entry, stats)
            }
            Entry::Vacant(slot) => {
                self.candidates.remove(command);
                let (stored, stats) =
                    StoredRun::new(&context, recorder, run, paint, frame, scratch_stops);
                (slot.insert(stored), stats)
            }
        };
        if let Some(fill) = context.trig_fill {
            entry
                .tables
                .settle_trig(recorder, fill, tables.shapes.len());
        }
        entry.last_used_frame = frame;
        let fill = fill_stats.then(|| entry.fill_for(run, root_scale, window, draws));
        (stats, fill, entry.tables.bound())
    }

    #[inline]
    pub(crate) fn needs_record_hint(&self) -> bool {
        self.staging.needs_reserve() || self.arena.needs_record_hint()
    }

    pub(crate) fn open_arena(&mut self, record_hint: usize) -> usize {
        let chunk = self.arena.chunks.len();
        self.arena.chunks.push(ArenaChunk::default());
        self.staging.clear();
        self.staging.reserve_records(record_hint);
        self.open_record_hint = record_hint;
        chunk
    }

    pub(crate) fn open_arena_records(&self) -> u32 {
        self.staging.record_count()
    }

    // The records the open chunk held at its last cut.
    pub(crate) fn cut_arena_records(&self) -> u32 {
        self.staging.window()
    }

    pub(crate) fn arena_accepts(&self, chunk: usize, run: &RunDraw) -> bool {
        debug_assert_eq!(
            chunk + 1,
            self.arena.chunks.len(),
            "only the open chunk accepts"
        );
        if self.staging.is_empty() {
            return true;
        }
        self.staging.fits(
            self.mode,
            run.tables().brushes().len().min(BRUSH_CHUNK),
            run.tables().stops().len().min(STOP_CHUNK),
        )
    }

    #[inline]
    pub(crate) fn arena_accepts_solid(&self, chunk: usize) -> bool {
        debug_assert_eq!(
            chunk + 1,
            self.arena.chunks.len(),
            "only the open chunk accepts"
        );
        self.staging.is_empty() || self.staging.fits(self.mode, 0, 0)
    }

    #[inline(never)]
    pub(crate) fn append_arena_solid(
        &mut self,
        chunk: usize,
        solid: &SolidFillDraw,
        (root_scale, turn, shift, skip): (f32, &SegmentTransform, [f32; 2], u32),
        key: crate::render::ShapePipelineKey,
        demand: (&mut PipelineDemand, &mut dyn FnMut() -> usize),
    ) -> Appended {
        debug_assert_eq!(
            chunk + 1,
            self.arena.chunks.len(),
            "only the open chunk appends"
        );
        let (mode, fill_tracking) = (self.mode, self.fill_tracking());
        let (mut body, curve) = solid.gpu_shape();
        let staging = &mut self.staging;
        let (placement_index, folded_offset) =
            staging.prepare_solid_placement(&solid.placement, (root_scale, turn, shift, skip));
        if fill_tracking == FillTracking::On {
            let class_segments = mode.storage.then(|| band_class_segments(0));
            let offset = folded_offset.unwrap_or(solid.placement.offset);
            let record = SolidFillDraw::shape_record_from(&body, &curve);
            staging
                .fill
                .add_record(&record, offset, root_scale, class_segments);
        }
        let records_start = staging.record_count();
        if let Some(offset) = folded_offset {
            body.rect[0] += offset.x;
            body.rect[1] += offset.y;
        }
        let occlusion = if body.rect[2] * body.rect[3] < OCCLUDER_MIN_AREA {
            SolidOcclusion::Small
        } else {
            SolidOcclusion::Check(solid)
        };
        body.placement = placement_index;
        staging.bodies.push(body);
        staging.curves.push(curve);
        let newest = staging.push_solid_draw(
            key,
            records_start,
            placement_index,
            fill_tracking,
            occlusion,
            demand,
        );
        Appended { records: 1, newest }
    }

    fn fill_tracking(&self) -> FillTracking {
        if self.fill_stats {
            FillTracking::On
        } else {
            FillTracking::Off
        }
    }

    // Copies `run` into the open chunk. `oldest` gives the oldest draw since
    // the chunk's last cut that the run may join.
    pub(crate) fn append_arena(
        &mut self,
        chunk: usize,
        run: &RunDraw,
        window: std::ops::Range<u32>,
        (root_scale, turn, shift, skip): (f32, SegmentTransform, [f32; 2], u32),
        (mut key_for, mut layout_of): (
            impl FnMut(&RecordSegment) -> crate::render::ShapePipelineKey,
            impl FnMut(crate::render::ShapePipelineKey) -> PathLayout,
        ),
        (pipelines, oldest): (&mut PipelineDemand, &mut dyn FnMut() -> usize),
    ) -> Appended {
        if STORES_RUNS && fills_tables(run) {
            self.note_arena_run(run);
        }
        let (from, mode, fill_tracking) = (window.start, self.mode, self.fill_tracking());
        debug_assert_eq!(
            chunk + 1,
            self.arena.chunks.len(),
            "only the open chunk appends"
        );
        let (staging, tables) = (&mut self.staging, run.tables());
        let (placement_index, folded_offset) =
            staging.prepare_placement(run, (root_scale, turn, shift, skip));
        let (mut taken, mut skipped, mut newest) = (0u32, 0u32, 0usize);
        for segment in run.segment_records() {
            if skipped + segment.count <= from {
                skipped += segment.count;
                continue;
            }
            if from + taken >= window.end {
                break;
            }
            let key = key_for(segment);
            let paths = segment.holds_paths().then(|| layout_of(key));
            let band_class = if mode.storage { segment.band_class } else { 0 };
            staging.arcs |= segment_holds_arcs(segment);
            let skip_in_segment = from.saturating_sub(skipped);
            skipped = skipped.max(from);
            let available = (segment.count - skip_in_segment).min(window.end - (from + taken));
            let slice_start = (segment.start + skip_in_segment) as usize;
            let slice_end = slice_start + available as usize;
            let records_start = staging.record_count();
            let sides_start = paths.map(|_| staging.side_count());
            let segment_start = taken;
            let mut stopped = false;
            if let Some(fold_offset) = folded_offset {
                let target = (fold_offset, root_scale, segment.band_class);
                let opts = (mode.storage, fill_tracking, placement_index);
                staging.extend_folded(tables, slice_start..slice_end, target, opts);
                taken += available;
            } else if paths.is_none() && segment.brushes <= 1 && fill_tracking == FillTracking::Off
            {
                staging.extend_plain(tables, slice_start..slice_end, placement_index);
                taken += available;
            } else {
                let room = staging.extend_brushed(
                    run,
                    slice_start..slice_end,
                    (root_scale, band_class, paths),
                    (mode, fill_tracking, placement_index),
                );
                stopped = room < available;
                taken += room;
            }
            if taken > segment_start {
                let drawn = DrawnSegment {
                    key,
                    band_class,
                    records: records_start..staging.record_count(),
                    sides: sides_start.map_or(0..0, |start| start..staging.side_count()),
                    occluders: segment.occluders,
                    kinds: segment.kinds,
                    arc_trig: ArcTrig::of(self.mode, self.trig_fill.as_ref(), segment),
                };
                // The run's own shapes may overlap: a later segment stays
                // behind none of them.
                let draw = staging.push_draw(
                    &drawn,
                    placement_index,
                    fill_tracking,
                    (&mut *pipelines, &mut || oldest().max(newest)),
                );
                newest = newest.max(draw);
            }
            if stopped || available < segment.count - skip_in_segment {
                break;
            }
        }
        Appended {
            records: taken,
            newest,
        }
    }

    pub(crate) fn recolor_last_arena_body(&mut self, color: [f32; 4]) {
        if let Some(body) = self.staging.bodies.last_mut() {
            body.color = color;
        }
    }

    pub(crate) fn arena_mesh_records(
        &mut self,
    ) -> (crate::mesh_fallback::MeshRecords<'_>, &[PlacementData]) {
        self.staging.lay_in_order();
        let staging = &self.staging;
        (
            crate::mesh_fallback::MeshRecords {
                bodies: &staging.bodies,
                curves: &staging.curves,
                brushes: &staging.brushes,
                stops: &staging.stops,
                sides: &staging.sides,
            },
            &staging.placements,
        )
    }

    pub(crate) fn cut_arena(
        &mut self,
        device: &wgpu::Device,
        chunk: usize,
        out: &mut Vec<RunDrawCall>,
    ) {
        debug_assert_eq!(
            chunk + 1,
            self.arena.chunks.len(),
            "only the open chunk cuts"
        );
        let start = out.len();
        self.staging.take_draws(out);
        self.ensure_strip_indices(device, &out[start..]);
    }

    pub(crate) fn discard_open_arena(&mut self, chunk: usize) {
        debug_assert_eq!(
            chunk + 1,
            self.arena.chunks.len(),
            "only the open chunk discards"
        );
        self.arena.chunks.pop();
        self.staging.clear();
        self.open_record_hint = 0;
    }

    pub(crate) fn close_arena(
        &mut self,
        device: &wgpu::Device,
        chunk: usize,
        out: &mut Vec<RunDrawCall>,
    ) -> Option<ShapeFill> {
        let record_hint = std::mem::take(&mut self.open_record_hint);
        if self.staging.is_empty() {
            return None;
        }
        self.cut_arena(device, chunk, out);
        let placed = self
            .arena
            .place(device, &self.layout, &self.staging.tables(), record_hint);
        self.arena.generations[placed.generation].arcs |= self.staging.arcs;
        self.arena.chunks[chunk] = placed;
        self.fill_stats.then_some(self.staging.fill)
    }
}

// What the open chunk took of a run: the count of its records, and the newest
// of the chunk's draws since the last cut that holds one.
pub(crate) struct Appended {
    pub(crate) records: u32,
    pub(crate) newest: usize,
}

// Whether `run` holds enough for tables of its own.
#[inline]
fn fills_tables(run: &RunDraw) -> bool {
    run.weight() >= STORE_RUN_MIN_WEIGHT
}

#[inline]
fn table_index(index: usize) -> u32 {
    let Ok(index) = u32::try_from(index) else {
        panic!("a run's tables fit in u32");
    };
    index
}

pub(crate) fn run_has_shapes(run: &RunDraw) -> bool {
    run.records > 0
}

#[cfg(test)]
#[path = "tests/run_store_tests.rs"]
mod tests;
