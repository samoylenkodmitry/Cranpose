// Retained GPU chunks of flat, unchanging sibling subtrees: compiled once into
// immutable shape and glyph buffers and replayed across full repaints and
// resizes without re-walking the subtree or re-uploading its geometry.

mod catalog;
use std::{ops::Range, rc::Rc};

pub(crate) use catalog::{
    RetainedCatalog, RetainedCatalogEntry, RetainedCatalogUpdate, RetainedChunkKey,
    RetainedChunkMeta, RetainedChunkRef, RetainedKeyBuilder, RetainedSpan, ShownChunkMask,
    ShownChunks, ShownRecorded, ShownReset,
};
use cranpose_core::collections::map::{Entry, HashMap};
use cranpose_ui_graphics::{
    BrushRecord, GradientStopRecord, ShapeRecordBody, ShapeRecordCurve, SliceSide,
};

use crate::{
    ablation::Ablation,
    draw_pass::{RunCalls, TrackedPass},
    frame_graph::{
        FrameCommandRecorder, FrameCommandStats, TEST_READBACK, UploadMode, align_u64_to,
        write_mapped,
    },
    owned::Owned,
    render::{
        GlyphInstance, GlyphQuads, GpuRenderer, PassDepth, PassFrame, TargetRect, bounded_scissor,
    },
    run_store::{
        ArenaBinding, BRUSH_CHUNK, EmptyRunTables, PLACEMENT_CHUNK, PlacementData, RunBufferMode,
        RunDrawCall, STOP_CHUNK,
    },
};

const GLYPH_QUAD_CORNERS: u32 = 4;
const RETAINED_IDLE_EPOCHS: u64 = 4;

#[cfg(not(any(
    target_arch = "wasm32",
    target_os = "android",
    target_os = "ios",
    target_os = "watchos",
)))]
const MAX_RETAINED_BYTES: usize = 64 * 1024 * 1024;

#[cfg(any(
    target_arch = "wasm32",
    target_os = "android",
    target_os = "ios",
    target_os = "watchos",
))]
const MAX_RETAINED_BYTES: usize = 24 * 1024 * 1024;

// Zero-padded full-chunk uniform buffers shared across retained subchunks with
// empty brush or stop tables on uniform-buffer (WebGL 2) backends.
struct EmptyUniformTables {
    brushes: wgpu::Buffer,
    stops: wgpu::Buffer,
}

impl EmptyUniformTables {
    fn new(device: &wgpu::Device, upload: UploadMode) -> Self {
        let make = |label: &'static str, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: align_u64_to(size, wgpu::COPY_BUFFER_ALIGNMENT),
                usage: upload.writable(wgpu::BufferUsages::UNIFORM | TEST_READBACK),
                mapped_at_creation: false,
            })
        };
        Self {
            brushes: make(
                "Retained Empty Uniform Brushes",
                (BRUSH_CHUNK * size_of::<BrushRecord>()) as u64,
            ),
            stops: make(
                "Retained Empty Uniform Stops",
                (STOP_CHUNK * size_of::<GradientStopRecord>()) as u64,
            ),
        }
    }
}

// One immutable shape arena subchunk owned by a `RetainedChunk`.
pub(crate) struct RetainedArenaSubchunk {
    vertex_buffer: wgpu::Buffer,
    _table_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    offsets: [u32; 5],
    // Where the sides of its paths begin in the vertex buffer.
    sides: u64,
    pub(crate) draws: Vec<RunDrawCall>,
    bytes: usize,
}

impl RetainedArenaSubchunk {
    pub(crate) fn binding(&self) -> ArenaBinding<'_> {
        ArenaBinding {
            records: [&self.vertex_buffer, &self.vertex_buffer],
            sides: (&self.vertex_buffer, self.sides),
            bind_group: &self.bind_group,
            offsets: self.offsets,
        }
    }
}

// Coalesced plain-glyph draw inside a `RetainedChunk`.
#[derive(Clone)]
pub(crate) struct RetainedGlyphDraw {
    pub(crate) atlas: Rc<Owned<wgpu::BindGroup>>,
    pub(crate) instances: Range<u32>,
    pub(crate) quads: GlyphQuads,
    pub(crate) scissor: Option<TargetRect>,
}

// One draw step inside a `RetainedChunk`, in exact pass z order.
#[derive(Clone)]
pub(crate) enum RetainedStep {
    Shapes {
        subchunk: usize,
        paint: Range<usize>,
        interiors: Option<Range<usize>>,
        clip: Option<TargetRect>,
        rel_depth: u32,
    },
    Glyphs {
        draws: Range<usize>,
        rel_depth: u32,
    },
}

// Compiled immutable GPU buffers and draw steps for one flat sibling span.
pub(crate) struct RetainedChunk {
    pub(crate) subchunks: Vec<RetainedArenaSubchunk>,
    pub(crate) glyph_buffer: Option<wgpu::Buffer>,
    pub(crate) glyph_draws: Vec<RetainedGlyphDraw>,
    pub(crate) glyph_pixels: f64,
    pub(crate) steps: Vec<RetainedStep>,
    pub(crate) depth_span: u32,
    pub(crate) has_occluders: bool,
    pub(crate) compiled_depth: PassDepth,
    pub(crate) compiled_origin_px: [f32; 2],
    pub(crate) atlas_generation: u64,
    pub(crate) ablation: Ablation,
    bytes: usize,
    last_used_epoch: u64,
}

impl RetainedChunk {
    pub(crate) fn new(
        subchunks: Vec<RetainedArenaSubchunk>,
        glyph_buffer: Option<(wgpu::Buffer, usize)>,
        glyph_draws: Vec<RetainedGlyphDraw>,
        glyph_pixels: f64,
        steps: Vec<RetainedStep>,
        compiled_origin_px: [f32; 2],
        (depth_span, compiled_depth, atlas_generation, ablation): (u32, PassDepth, u64, Ablation),
    ) -> Self {
        let mut bytes: usize = subchunks.iter().map(|sub| sub.bytes).sum();
        let glyph_buf = glyph_buffer.map(|(buffer, buf_bytes)| {
            bytes = bytes.saturating_add(buf_bytes);
            buffer
        });
        let has_occluders = subchunks
            .iter()
            .any(|sub| sub.draws.iter().any(|draw| draw.occluders));
        Self {
            subchunks,
            glyph_buffer: glyph_buf,
            glyph_draws,
            glyph_pixels,
            steps,
            depth_span,
            has_occluders,
            compiled_depth,
            compiled_origin_px,
            atlas_generation,
            ablation,
            bytes,
            last_used_epoch: 0,
        }
    }

    pub(crate) fn matches_pass(
        &self,
        depth: PassDepth,
        atlas_gen: u64,
        ablation: Ablation,
    ) -> bool {
        (self.glyph_draws.is_empty() || self.atlas_generation == atlas_gen)
            && self.ablation == ablation
            && self.compiled_depth == depth
    }
}

// Cache of compiled `RetainedChunk`s owned by `GpuRenderer`.
#[derive(Default)]
pub(crate) struct RetainedPassCache {
    chunks: HashMap<RetainedChunkKey, RetainedChunk>,
    empty_uniforms: Option<EmptyUniformTables>,
    total_bytes: usize,
    epoch: u64,
    dirty: bool,
    last_atlas_generation: u64,
    last_ablation: Ablation,
}

impl RetainedPassCache {
    pub(crate) fn begin_frame(&mut self, atlas_generation: u64, ablation: Ablation) {
        if !self.chunks.is_empty() {
            if self.last_ablation != ablation {
                self.invalidate();
            } else if self.last_atlas_generation != atlas_generation {
                let before = self.chunks.len();
                let total = &mut self.total_bytes;
                self.chunks.retain(|_, chunk| {
                    let keep = chunk.glyph_draws.is_empty();
                    if !keep {
                        *total = total.saturating_sub(chunk.bytes);
                    }
                    keep
                });
                if self.chunks.len() != before {
                    self.dirty = true;
                }
            }
        }
        self.last_atlas_generation = atlas_generation;
        self.last_ablation = ablation;
    }

    pub(crate) fn end_unculled_frame(&mut self) {
        self.epoch = self.epoch.saturating_add(1);
        let cutoff = self.epoch.saturating_sub(RETAINED_IDLE_EPOCHS);
        let before = self.chunks.len();
        let total = &mut self.total_bytes;
        self.chunks.retain(|_, chunk| {
            let keep = chunk.last_used_epoch >= cutoff;
            if !keep {
                *total = total.saturating_sub(chunk.bytes);
            }
            keep
        });
        if self.chunks.len() != before {
            self.dirty = true;
        }
    }

    pub(crate) fn lookup_mut(
        &mut self,
        key: RetainedChunkKey,
        depth: PassDepth,
        atlas_gen: u64,
        ablation: Ablation,
    ) -> Option<&RetainedChunk> {
        let epoch = self.epoch;
        let chunk = self.chunks.get_mut(&key)?;
        if !chunk.matches_pass(depth, atlas_gen, ablation) {
            return None;
        }
        chunk.last_used_epoch = epoch;
        Some(chunk)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub(crate) fn lookup(&self, key: RetainedChunkKey) -> Option<&RetainedChunk> {
        self.chunks.get(&key)
    }

    // Commits a frame-staged retained chunk after GPU submission.
    pub(crate) fn commit_insert(&mut self, key: RetainedChunkKey, mut chunk: RetainedChunk) {
        if chunk.bytes > MAX_RETAINED_BYTES {
            return;
        }
        chunk.last_used_epoch = self.epoch;
        if let Entry::Occupied(mut existing) = self.chunks.entry(key) {
            self.total_bytes = self.total_bytes.saturating_sub(existing.get().bytes);
            self.total_bytes = self.total_bytes.saturating_add(chunk.bytes);
            existing.insert(chunk);
            self.dirty = true;
            return;
        }
        while self.total_bytes.saturating_add(chunk.bytes) > MAX_RETAINED_BYTES
            && !self.chunks.is_empty()
        {
            let Some((&oldest_key, _)) = self
                .chunks
                .iter()
                .min_by_key(|(_, entry)| entry.last_used_epoch)
            else {
                break;
            };
            if let Some(removed) = self.chunks.remove(&oldest_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(chunk.bytes);
        self.chunks.insert(key, chunk);
        self.dirty = true;
    }

    pub(crate) fn invalidate(&mut self) {
        if !self.chunks.is_empty() {
            self.chunks.clear();
            self.total_bytes = 0;
            self.dirty = true;
        }
    }

    pub(crate) fn take_catalog_update(&mut self) -> Option<RetainedCatalogUpdate> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        let entries = self
            .chunks
            .iter()
            .map(|(&key, chunk)| RetainedCatalogEntry {
                key,
                has_occluders: chunk.has_occluders,
                depth_span: chunk.depth_span,
            })
            .collect();
        Some(RetainedCatalogUpdate { entries })
    }

    fn empty_uniforms(&mut self, device: &wgpu::Device, upload: UploadMode) -> &EmptyUniformTables {
        self.empty_uniforms
            .get_or_insert_with(|| EmptyUniformTables::new(device, upload))
    }
}

// Slices of staged shape tables ready to be packed into an immutable subchunk.
#[derive(Clone, Copy)]
pub(crate) struct StagedSubchunkTables<'a> {
    pub(crate) bodies: &'a [ShapeRecordBody],
    pub(crate) curves: &'a [ShapeRecordCurve],
    pub(crate) brushes: &'a [BrushRecord],
    pub(crate) stops: &'a [GradientStopRecord],
    pub(crate) placements: &'a [PlacementData],
    pub(crate) sides: &'a [SliceSide],
}

struct TableLayout {
    brushes: (u64, u64),
    stops: (u64, u64),
    placements: (u64, u64),
    total: u64,
}

fn plan_table_layout(
    mode: RunBufferMode,
    alignment: u64,
    (brushes_len, stops_len, placements_len): (usize, usize, usize),
) -> TableLayout {
    let mut cursor = 0u64;
    let mut slot = |len: usize, uniform_bytes: u64| {
        if len == 0 {
            return (0, 0);
        }
        let off = cursor;
        let bind_size = if mode.storage {
            len as u64
        } else {
            uniform_bytes
        };
        cursor = align_u64_to(off + bind_size, alignment);
        (off, bind_size)
    };
    let brushes = slot(brushes_len, (BRUSH_CHUNK * size_of::<BrushRecord>()) as u64);
    let stops = slot(
        stops_len,
        (STOP_CHUNK * size_of::<GradientStopRecord>()) as u64,
    );
    let placements_off = cursor;
    let placements_size = if mode.storage {
        (placements_len as u64).max(size_of::<PlacementData>() as u64)
    } else {
        (PLACEMENT_CHUNK * size_of::<PlacementData>()) as u64
    };
    let total = align_u64_to(
        placements_off + placements_size,
        wgpu::COPY_BUFFER_ALIGNMENT,
    )
    .max(wgpu::COPY_BUFFER_ALIGNMENT);
    TableLayout {
        brushes,
        stops,
        placements: (placements_off, placements_size),
        total,
    }
}

fn table_binding<'a>(
    table_buffer: &'a wgpu::Buffer,
    bind_size: u64,
    empty_uniform: Option<(&'a wgpu::Buffer, u64)>,
    empty_storage: &'a wgpu::Buffer,
) -> wgpu::BindingResource<'a> {
    if bind_size > 0 {
        return wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: table_buffer,
            offset: 0,
            size: wgpu::BufferSize::new(bind_size),
        });
    }
    match empty_uniform {
        Some((buffer, size)) => wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer,
            offset: 0,
            size: wgpu::BufferSize::new(size),
        }),
        None => empty_storage.as_entire_binding(),
    }
}

pub(crate) struct RetainedUploadTarget<'a> {
    pub(crate) device: &'a wgpu::Device,
    pub(crate) layout: &'a wgpu::BindGroupLayout,
    pub(crate) mode: RunBufferMode,
    pub(crate) upload: UploadMode,
    pub(crate) alignment: u64,
    pub(crate) empty_storage: &'a EmptyRunTables,
}

// Packs staged shape tables into one vertex buffer and one table buffer on the
// GPU, compatible with both storage and WebGL 2 uniform buffer modes.
pub(crate) fn upload_retained_subchunk<C: FrameCommandRecorder>(
    target: &RetainedUploadTarget<'_>,
    cache: &mut RetainedPassCache,
    tables: StagedSubchunkTables<'_>,
    draws: Vec<RunDrawCall>,
    recorder: &mut C,
) -> (RetainedArenaSubchunk, FrameCommandStats) {
    let &RetainedUploadTarget {
        device,
        layout,
        mode,
        upload,
        alignment,
        empty_storage,
    } = target;
    let mut stats = FrameCommandStats::default();
    let bodies: &[u8] = bytemuck::cast_slice(tables.bodies);
    let curves: &[u8] = bytemuck::cast_slice(tables.curves);
    let brushes: &[u8] = bytemuck::cast_slice(tables.brushes);
    let stops: &[u8] = bytemuck::cast_slice(tables.stops);
    let placements: &[u8] = bytemuck::cast_slice(tables.placements);
    let sides: &[u8] = bytemuck::cast_slice(tables.sides);

    let curves_off = align_u64_to(bodies.len() as u64, alignment);
    let sides_off = align_u64_to(
        curves_off + curves.len() as u64,
        wgpu::COPY_BUFFER_ALIGNMENT,
    );
    let vertex_size = align_u64_to(sides_off + sides.len() as u64, wgpu::COPY_BUFFER_ALIGNMENT)
        .max(wgpu::COPY_BUFFER_ALIGNMENT);
    let vertex_target = RetainedBufferTarget::create(
        device,
        "Retained Chunk Records",
        vertex_size,
        upload,
        wgpu::BufferUsages::VERTEX,
    );
    stats += vertex_target.write(0, bodies);
    stats += vertex_target.write(curves_off, curves);
    if !sides.is_empty() {
        stats += vertex_target.write(sides_off, sides);
    }
    let vertex_buffer = vertex_target.finish(recorder);

    let plan = plan_table_layout(
        mode,
        alignment,
        (brushes.len(), stops.len(), placements.len()),
    );
    let table_target = RetainedBufferTarget::create(
        device,
        "Retained Chunk Tables",
        plan.total,
        upload,
        mode.usage(),
    );
    if !brushes.is_empty() {
        stats += table_target.write(plan.brushes.0, brushes);
    }
    if !stops.is_empty() {
        stats += table_target.write(plan.stops.0, stops);
    }
    stats += table_target.write(plan.placements.0, placements);
    let table_buffer = table_target.finish(recorder);

    let bind_group = create_retained_bind_group(
        device,
        layout,
        (mode, upload),
        (&table_buffer, &plan, empty_storage, cache),
    );
    let offsets = [
        0u32,
        u32::try_from(curves_off).expect("retained chunk curve offset fits u32"),
        u32::try_from(plan.brushes.0).expect("retained chunk brush offset fits u32"),
        u32::try_from(plan.stops.0).expect("retained chunk stop offset fits u32"),
        u32::try_from(plan.placements.0).expect("retained chunk placement offset fits u32"),
    ];
    let subchunk = RetainedArenaSubchunk {
        vertex_buffer,
        _table_buffer: table_buffer,
        bind_group,
        offsets,
        sides: sides_off,
        draws,
        bytes: usize::try_from(vertex_size + plan.total).expect("subchunk bytes fit usize"),
    };
    (subchunk, stats)
}

fn create_retained_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    (mode, upload): (RunBufferMode, UploadMode),
    (table_buffer, plan, empty_storage, cache): (
        &wgpu::Buffer,
        &TableLayout,
        &EmptyRunTables,
        &mut RetainedPassCache,
    ),
) -> wgpu::BindGroup {
    let empty_uniforms = (!mode.storage).then(|| cache.empty_uniforms(device, upload));
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Retained Chunk Bind Group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 1,
                resource: table_binding(
                    table_buffer,
                    plan.brushes.1,
                    empty_uniforms
                        .map(|e| (&e.brushes, (BRUSH_CHUNK * size_of::<BrushRecord>()) as u64)),
                    empty_storage.buffer(2),
                ),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: table_binding(
                    table_buffer,
                    plan.stops.1,
                    empty_uniforms.map(|e| {
                        (
                            &e.stops,
                            (STOP_CHUNK * size_of::<GradientStopRecord>()) as u64,
                        )
                    }),
                    empty_storage.buffer(3),
                ),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: table_buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(plan.placements.1),
                }),
            },
        ],
    })
}

enum RetainedBufferTarget {
    Direct(wgpu::Buffer),
    #[cfg(not(target_arch = "wasm32"))]
    Staged {
        buffer: wgpu::Buffer,
        staging: wgpu::Buffer,
        size: u64,
    },
}

impl RetainedBufferTarget {
    // On native `UploadMode::Copied`, writing into a one-shot `MAP_WRITE`
    // staging buffer and copying once into a `COPY_DST` destination avoids
    // `wgpu-core`'s full-buffer `write_zeros()` on `mapped_at_creation`
    // buffers without `MAP_WRITE` and avoids inflating the frame staging belt.
    fn create(
        device: &wgpu::Device,
        label: &'static str,
        size: u64,
        upload: UploadMode,
        base_usage: wgpu::BufferUsages,
    ) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(upload, UploadMode::Copied) {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: base_usage | wgpu::BufferUsages::COPY_DST | TEST_READBACK,
                mapped_at_creation: false,
            });
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Retained Chunk Upload Staging"),
                size,
                usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: true,
            });
            return Self::Staged {
                buffer,
                staging,
                size,
            };
        }
        let usage = match upload {
            UploadMode::Copied => base_usage | TEST_READBACK,
            UploadMode::Mapped(_) => upload.writable(base_usage | TEST_READBACK),
        };
        Self::Direct(device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: true,
        }))
    }

    fn write(&self, offset: u64, bytes: &[u8]) -> FrameCommandStats {
        let target = match self {
            Self::Direct(buffer) => buffer,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Staged { staging, .. } => staging,
        };
        write_mapped(target, offset, bytes)
    }

    fn finish<C: FrameCommandRecorder>(self, recorder: &mut C) -> wgpu::Buffer {
        #[cfg(target_arch = "wasm32")]
        let _ = recorder;
        match self {
            Self::Direct(buffer) => {
                buffer.unmap();
                buffer
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::Staged {
                buffer,
                staging,
                size,
            } => {
                staging.unmap();
                recorder.copy_buffer(&staging, &buffer, size);
                crate::retired::retire_buffer(staging);
                buffer
            }
        }
    }
}

// Uploads a slice of plain glyph instances into an immutable retained vertex
// buffer and returns the buffer, its byte size, and upload stats.
pub(crate) fn upload_retained_glyphs<C: FrameCommandRecorder>(
    device: &wgpu::Device,
    upload: UploadMode,
    glyphs: &[GlyphInstance],
    recorder: &mut C,
) -> (wgpu::Buffer, usize, FrameCommandStats) {
    let bytes: &[u8] = bytemuck::cast_slice(glyphs);
    let size = align_u64_to(bytes.len().max(1) as u64, wgpu::COPY_BUFFER_ALIGNMENT);
    let target = RetainedBufferTarget::create(
        device,
        "Retained Chunk Glyphs",
        size,
        upload,
        wgpu::BufferUsages::VERTEX,
    );
    let stats = target.write(0, bytes);
    let buffer = target.finish(recorder);
    (
        buffer,
        usize::try_from(size).expect("glyph buffer bytes fit usize"),
        stats,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameScope {
    Whole,
    Part,
}

impl FrameScope {
    pub(crate) fn of(repaint: &crate::frame::Repaint) -> Self {
        if matches!(repaint, crate::frame::Repaint::Whole) {
            Self::Whole
        } else {
            Self::Part
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "retained chunk drawing lives in retained_pass"
)]
impl GpuRenderer {
    pub(crate) fn glyph_atlas_generation(&self) -> u64 {
        self.text.glyph_atlas_generation()
    }

    pub(crate) fn begin_retained_frame(&mut self) {
        self.retained_miss = false;
        self.retained_chunks
            .begin_frame(self.text.glyph_atlas_generation(), self.ablation);
    }

    pub(crate) fn retained_ready(&self) -> bool {
        !self.depth_gate.stayed_closed()
            && (!self.retained_chunks.is_empty()
                || (!self.frame_stats.drew_stand_in() && !self.pipelines.drew_placeholder.get()))
    }

    pub(crate) fn retained_defers_pipelines(&self) -> bool {
        self.pipelines.compiler.is_active() || self.pipelines.shape_pipelines.stands_in()
    }

    pub(crate) fn retained_glyph_quads_ready(&self, depth: PassDepth, quads: GlyphQuads) -> bool {
        self.pipelines.glyph_atlas_pipeline_ready_now(depth, quads)
    }

    pub(crate) fn end_retained_frame(
        &mut self,
        scope: FrameScope,
        returns: &mut crate::frame_packet::RenderReturns,
    ) {
        if scope == FrameScope::Whole {
            self.retained_chunks.end_unculled_frame();
        }
        returns.retained_catalog = self.retained_chunks.take_catalog_update();
        returns.retained_ready = Some(self.retained_ready());
    }

    pub(crate) fn upload_staged_retained_subchunk<C: FrameCommandRecorder>(
        &mut self,
        staged: crate::run_store::retained::StagedArenaSubchunk,
        draws: Vec<RunDrawCall>,
        recorder: &mut C,
    ) -> RetainedArenaSubchunk {
        let (subchunk, stats, fill) = crate::run_store::retained::upload_staged_subchunk(
            &mut self.run_store,
            &self.device,
            staged,
            draws,
            &mut self.retained_chunks,
            recorder,
        );
        self.frame_stats.record_command_stats(stats);
        if let Some(fill) = fill {
            self.frame_stats.add_shape_fill(fill);
        }
        subchunk
    }

    pub(crate) fn place_staged_ordinary_subchunk(
        &mut self,
        staged: crate::run_store::retained::StagedArenaSubchunk,
    ) -> usize {
        let (chunk, fill) = crate::run_store::retained::place_staged_as_ordinary(
            &mut self.run_store,
            &self.device,
            staged,
        );
        if let Some(fill) = fill {
            self.frame_stats.add_shape_fill(fill);
        }
        chunk
    }

    pub(crate) fn draw_retained_shapes(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        chunk: &RetainedChunk,
        (subchunk_index, draws): (usize, &[RunDrawCall]),
        calls: RunCalls<'_>,
    ) -> Result<(), String> {
        let subchunk = &chunk.subchunks[subchunk_index];
        let calls = RunCalls { draws, ..calls };
        self.draw_run_calls(pass, &subchunk.binding(), calls)
    }

    pub(crate) fn draw_retained_glyphs(
        &self,
        pass: &mut TrackedPass<'_, '_>,
        chunk: &RetainedChunk,
        draw_range: Range<usize>,
        uniform_slot: usize,
        bound: Option<TargetRect>,
        frame: PassFrame,
    ) -> Result<(), String> {
        let draws = &chunk.glyph_draws[draw_range];
        if draws.is_empty() {
            return Ok(());
        }
        let buffer = chunk
            .glyph_buffer
            .as_ref()
            .ok_or_else(|| "retained glyph batch without glyph buffer".to_string())?;
        let whole_target = frame.scissor(bound);
        self.frame_stats.bump_text();
        let mut bound_atlas: Option<&Rc<Owned<wgpu::BindGroup>>> = None;
        let mut bound_pipeline: Option<GlyphQuads> = None;
        let mut vertex_bound = false;
        let mut count = 0u32;
        for draw in draws {
            let scissor = draw.scissor.map_or(Some(whole_target), |scissor| {
                bounded_scissor(scissor, bound)
            });
            let Some((x, y, width, height)) = scissor else {
                continue;
            };
            pass.set_scissor_rect(x, y, width, height);
            if !bound_atlas.is_some_and(|atlas| Rc::ptr_eq(atlas, &draw.atlas)) {
                pass.set_bind_group(1, &draw.atlas, &[]);
                bound_atlas = Some(&draw.atlas);
            }
            if bound_pipeline != Some(draw.quads) {
                let Some(pipeline) =
                    self.pipelines
                        .glyph_atlas_pipeline(&self.frame_stats, frame.depth, draw.quads)
                else {
                    continue;
                };
                pass.set_pipeline(pipeline);
                bound_pipeline = Some(draw.quads);
            }
            if !vertex_bound {
                self.viewport_uniforms.bind(pass, uniform_slot)?;
                pass.set_vertex_buffer(0, buffer.slice(..));
                vertex_bound = true;
            }
            pass.draw(0..GLYPH_QUAD_CORNERS, draw.instances.clone());
            count += 1;
        }
        self.frame_stats.add_draw_calls(count);
        Ok(())
    }
}
