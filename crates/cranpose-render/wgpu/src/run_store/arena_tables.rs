// The frame's arena tables: the per-pass chunks small runs are copied
// into, in generations a copied arena keeps and a mapped arena cycles.

use super::{
    ArcTrigFill, ArenaChunk, ArenaGeneration, ArenaUpload, BODY_BUFFER, BRUSH_BUFFER, BRUSH_CHUNK,
    BUFFER_COUNT, CURVE_BUFFER, ELEMENT_SIZES, FrameCommandRecorder, FrameCommandStats,
    INITIAL_ARENA_RECORDS, INITIAL_BRUSHES, INITIAL_PLACEMENTS, INITIAL_STOPS,
    MAX_POOLED_GENERATIONS, MapRequests, MappedPool, PLACEMENT_CHUNK, RunBufferMode, STOP_CHUNK,
    UploadMode, UploadPlacement, align_u64_to, place_upload,
};
use crate::idle_pool::RecentPeak;

// A copied arena keeps its last generation from frame to frame, since the
// copies into it queue behind the draws that read it. A mapped arena writes
// each placement into a generation it keeps mapped until the frame is
// staged; its generations then cycle through a `MappedPool` while the GPU
// reads them.
pub(crate) struct ArenaTables {
    mode: RunBufferMode,
    upload: UploadMode,
    alignment: u64,
    max_storage_binding: u64,
    pub(super) bindings: [u64; BUFFER_COUNT],
    pub(super) generations: Vec<ArenaGeneration>,
    pub(super) chunks: Vec<ArenaChunk>,
    pool: Option<MappedPool<ArenaGeneration>>,
    pub(super) requests: MapRequests,
    // The bytes of each table the last mapped frame placed: a frame opens
    // in a generation that holds them.
    last_totals: [u64; BUFFER_COUNT],
    // Whether the frame's mapped generations were unmapped for its submit.
    sealed: bool,
    // The frame's mapped writes so far, reported when it is staged.
    written: FrameCommandStats,
    // The most bytes of each table a frame placed lately: a generation far
    // larger than recent frames fill goes, so the first frame of a screen,
    // which places every run, does not hold its size for the frames after.
    recent: [RecentPeak; BUFFER_COUNT],
}

fn grown_capacities(
    mode: RunBufferMode,
    max_storage_binding: u64,
    placements: &[UploadPlacement; BUFFER_COUNT],
    current: Option<&ArenaGeneration>,
    record_hint: usize,
) -> [u64; BUFFER_COUNT] {
    std::array::from_fn(|index| {
        let least = (INITIAL_ARENA_CAPACITIES[index] * ELEMENT_SIZES[index]) as u64;
        let floor = if index < BRUSH_BUFFER {
            let hinted = (record_hint as u64).saturating_mul(ELEMENT_SIZES[index] as u64);
            (if mode.storage {
                hinted.min(max_storage_binding)
            } else {
                hinted
            })
            .max(least)
        } else {
            least
        };
        match placements[index] {
            // Without storage buffers a page's first chunk ends at any count of
            // records. The buffer takes a power of two of them, so the page's
            // other chunks mostly fit and it does not grow again.
            UploadPlacement::Grow(capacity) if !mode.storage && index < BRUSH_BUFFER => {
                capacity.max(floor).next_power_of_two()
            }
            UploadPlacement::Grow(capacity) => capacity.max(floor),
            UploadPlacement::At(_) => current
                .map_or(floor, |generation| generation.capacities[index])
                .max(least),
        }
    })
}

const INITIAL_ARENA_CAPACITIES: [usize; BUFFER_COUNT] = [
    INITIAL_ARENA_RECORDS,
    INITIAL_ARENA_RECORDS,
    INITIAL_BRUSHES,
    INITIAL_STOPS,
    INITIAL_PLACEMENTS,
];

// The elements a uniform block binds of each table. Record bodies and curves
// bind as vertex buffers (`set_vertex_buffer`), so no block bounds them.
const UNIFORM_CHUNKS: [usize; BUFFER_COUNT] = [0, 0, BRUSH_CHUNK, STOP_CHUNK, PLACEMENT_CHUNK];

impl ArenaTables {
    pub(super) fn new(
        mode: RunBufferMode,
        upload: UploadMode,
        alignment: u64,
        max_storage_binding: u64,
    ) -> Self {
        Self {
            mode,
            upload,
            alignment,
            max_storage_binding,
            bindings: first_bindings(mode),
            generations: Vec::new(),
            chunks: Vec::new(),
            pool: upload.pool(),
            requests: MapRequests::default(),
            last_totals: [0; BUFFER_COUNT],
            sealed: false,
            written: FrameCommandStats::default(),
            recent: std::array::from_fn(|_| RecentPeak::default()),
        }
    }

    #[inline]
    pub(super) fn needs_record_hint(&self) -> bool {
        self.generations.is_empty() && self.last_totals[BODY_BUFFER] == 0
    }

    fn widen_bindings(&mut self, lens: &[u64; BUFFER_COUNT]) {
        if !self.mode.storage {
            return;
        }
        for index in BRUSH_BUFFER..BUFFER_COUNT {
            let needed = lens[index];
            if needed > self.bindings[index] {
                // Grow with headroom so streaming increments do not spawn a
                // fresh ArenaGeneration on every few frames.
                let grown = needed
                    .next_power_of_two()
                    .min(self.max_storage_binding)
                    .max(needed);
                self.bindings[index] = grown;
            }
        }
    }

    #[expect(
        clippy::inline_always,
        reason = "inlines into place with one loop; out-of-line reserve_place added +34 Ir/call on every steady row and +255 B on wasm32"
    )]
    #[inline(always)]
    fn place_with(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        lens: &[u64; BUFFER_COUNT],
        record_hint: usize,
        mut write_table: impl FnMut(&mut ArenaGeneration, usize, u64, UploadMode) -> FrameCommandStats,
    ) -> (usize, [u32; BUFFER_COUNT]) {
        self.widen_bindings(lens);
        let current = self.generations.last();
        let placements: [UploadPlacement; BUFFER_COUNT] = std::array::from_fn(|index| {
            let cursor = if lens[index] == 0 {
                0
            } else {
                current.map_or(0, |generation| generation.cursors[index])
            };
            place_upload(
                cursor,
                lens[index],
                self.bindings[index],
                self.table_alignment(index),
                current.map(|generation| generation.capacities[index]),
            )
        });
        // The chunks a generation holds bind its bind group: one bound with
        // smaller tables takes no more chunks.
        let stale = current.is_some_and(|generation| generation.bindings != self.bindings);
        let grows = placements
            .iter()
            .any(|placement| matches!(placement, UploadPlacement::Grow(_)))
            || (stale && current.is_some_and(ArenaGeneration::placed));
        if grows {
            let capacities = grown_capacities(
                self.mode,
                self.max_storage_binding,
                &placements,
                current,
                record_hint,
            );
            let generation = self.open(device, layout, capacities);
            self.generations.push(generation);
        } else if stale && let Some(generation) = self.generations.last_mut() {
            generation.rebind(device, layout, self.bindings);
        }
        let index = self.generations.len() - 1;
        let generation = &mut self.generations[index];
        let mode = self.upload;
        let mut written = FrameCommandStats::default();
        let offsets = std::array::from_fn(|table| {
            if lens[table] == 0 {
                return 0;
            }
            let offset = match placements[table] {
                UploadPlacement::At(offset) if !grows => offset,
                _ => 0,
            };
            written += write_table(generation, table, offset, mode);
            u32::try_from(offset).expect("a frame's arena tables fit a dynamic offset")
        });
        self.written += written;
        (index, offsets)
    }

    pub(super) fn place(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        upload: &ArenaUpload<'_>,
        record_hint: usize,
    ) -> ArenaChunk {
        let lens: [u64; BUFFER_COUNT] = std::array::from_fn(|index| upload.len(index) as u64);
        let (index, offsets) = self.place_with(
            device,
            layout,
            &lens,
            record_hint,
            |generation, table, offset, mode| generation.write(table, offset, upload, mode),
        );
        ArenaChunk {
            generation: index,
            offsets,
            sides: u64::from(offsets[BRUSH_BUFFER]) + upload.tables[BRUSH_BUFFER].len() as u64,
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    #[cold]
    #[inline(never)]
    pub(super) fn place_solid_slices(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        placement: super::PlacementData,
        buffers: &[(
            &[cranpose_ui_graphics::ShapeRecordBody],
            &[cranpose_ui_graphics::ShapeRecordCurve],
        )],
        slices: &[super::SolidSlice],
        record_hint: usize,
    ) -> ArenaChunk {
        let total_records: usize = slices.iter().map(|slice| slice.range.len()).sum();
        let bodies_bytes = total_records * ELEMENT_SIZES[BODY_BUFFER];
        let curves_bytes = total_records * ELEMENT_SIZES[CURVE_BUFFER];
        let placement_bytes = bytemuck::bytes_of(&placement);
        let lens = [
            bodies_bytes as u64,
            curves_bytes as u64,
            0,
            0,
            placement_bytes.len() as u64,
        ];
        let (index, offsets) = self.place_with(
            device,
            layout,
            &lens,
            record_hint.max(total_records),
            |generation, table, offset, mode| match table {
                BODY_BUFFER => {
                    let mut parts = slices.iter().map(|slice| {
                        bytemuck::cast_slice(&buffers[slice.worker].0[slice.range.clone()])
                    });
                    generation.write_parts(BODY_BUFFER, offset, bodies_bytes, mode, &mut parts)
                }
                CURVE_BUFFER => {
                    let mut parts = slices.iter().map(|slice| {
                        bytemuck::cast_slice(&buffers[slice.worker].1[slice.range.clone()])
                    });
                    generation.write_parts(CURVE_BUFFER, offset, curves_bytes, mode, &mut parts)
                }
                super::PLACEMENT_BUFFER => generation.write_parts(
                    super::PLACEMENT_BUFFER,
                    offset,
                    placement_bytes.len(),
                    mode,
                    &mut std::iter::once(placement_bytes),
                ),
                _ => FrameCommandStats::default(),
            },
        );
        ArenaChunk {
            generation: index,
            offsets,
            sides: u64::from(offsets[BRUSH_BUFFER]),
        }
    }

    // A generation of at least `capacities` bytes per table: a mapped arena
    // reuses a free one, which at a frame's start holds the last frame's
    // tables with room to grow, and makes one when none is free. Free
    // generations that do not hold the frame's tables go, and those far
    // larger than recent frames fill.
    fn open(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        capacities: [u64; BUFFER_COUNT],
    ) -> ArenaGeneration {
        let modes = (self.mode, self.upload);
        if !self.upload.is_mapped() {
            return ArenaGeneration::new(device, layout, modes, capacities, self.bindings);
        }
        let wanted = if self.generations.is_empty() {
            std::array::from_fn(|index| {
                let last = self.last_totals[index];
                capacities[index].max(align_u64_to(last + last / 4, self.table_alignment(index)))
            })
        } else {
            capacities
        };
        let recent = &self.recent;
        let upload = self.upload;
        let taken = self.pool.as_mut().and_then(|pool| {
            pool.take(device, |free| {
                free.retain(|generation| {
                    generation.holds(wanted) && !oversized(generation, recent, upload)
                });
                free.pop()
            })
        });
        match taken {
            Some(mut generation) => {
                generation.clear(&self.recent);
                if generation.bindings != self.bindings {
                    generation.rebind(device, layout, self.bindings);
                }
                generation
            }
            None => ArenaGeneration::new(device, layout, modes, wanted, self.bindings),
        }
    }

    // Record bodies and curves bind as vertex buffers (`set_vertex_buffer`),
    // never with dynamic bind-group offsets, and `fill_trig` binds both from
    // offset 0; packing each at its element size keeps `body_offset / 64 ==
    // curve_offset / 32` without 256/512 B zero padding between chunks.
    fn table_alignment(&self, table: usize) -> u64 {
        if table == BODY_BUFFER || table == CURVE_BUFFER {
            ELEMENT_SIZES[table] as u64
        } else {
            self.alignment
        }
    }

    pub(super) fn fill_trig(
        &mut self,
        device: &wgpu::Device,
        recorder: &mut impl FrameCommandRecorder,
        fill: &ArcTrigFill,
    ) {
        let mut generations = self
            .generations
            .iter_mut()
            .filter(|generation| generation.arcs)
            .peekable();
        if generations.peek().is_none() {
            return;
        }
        let mut pass = recorder.begin_frame_compute_pass(device, "Arena Arc Trig Fill");
        for generation in generations {
            let rows = generation.cursors[CURVE_BUFFER] / ELEMENT_SIZES[CURVE_BUFFER] as u64;
            let buffers = &generation.buffers;
            let capacity = [BODY_BUFFER, CURVE_BUFFER]
                .map(|table| generation.capacities[table] / ELEMENT_SIZES[table] as u64);
            let bind_group = generation.trig_fill.get_or_insert_with(|| {
                fill.bind(
                    (&buffers[BODY_BUFFER], 0),
                    (&buffers[CURVE_BUFFER], 0),
                    capacity[0].min(capacity[1]),
                )
            });
            fill.dispatch(
                &mut pass,
                bind_group,
                u32::try_from(rows).unwrap_or(u32::MAX),
            );
        }
    }

    pub(super) fn stage_pending(
        &mut self,
        device: &wgpu::Device,
        recorder: &mut impl FrameCommandRecorder,
    ) -> FrameCommandStats {
        if self.generations.is_empty() {
            return std::mem::take(&mut self.written);
        }
        if self.upload.is_mapped() {
            for generation in &self.generations {
                for buffer in &generation.buffers {
                    buffer.unmap();
                }
            }
            self.sealed = true;
            self.last_totals = std::array::from_fn(|table| {
                self.generations
                    .iter()
                    .map(|generation| generation.cursors[table])
                    .sum()
            });
            return std::mem::take(&mut self.written);
        }
        let mut stats = FrameCommandStats::default();
        for generation in &mut self.generations {
            for (buffer, staged) in generation.buffers.iter().zip(&mut generation.staged) {
                if staged.is_empty() {
                    continue;
                }
                let alignment = wgpu::COPY_BUFFER_ALIGNMENT as usize;
                let padded = staged.len().div_ceil(alignment) * alignment;
                staged.resize(padded, 0);
                stats += recorder.stage_frame_buffer_copy(device, buffer, 0, staged);
            }
        }
        stats
    }

    // Ends the frame: a mapped arena's staged generations go to the pool,
    // to map again once the frame is submitted; otherwise the last
    // generation stays for the next frame, unless it is far larger than
    // recent frames fill. A mapped generation the frame never staged is
    // still mapped and stays writable.
    pub(super) fn reset(&mut self) {
        self.written = FrameCommandStats::default();
        let first = first_bindings(self.mode);
        let placed = match self.generations.as_slice() {
            [] => [0; BUFFER_COUNT],
            [only] => only.cursors,
            many => std::array::from_fn(|table| {
                many.iter()
                    .map(|generation| generation.cursors[table])
                    .sum()
            }),
        };
        for (table, recent) in self.recent.iter_mut().enumerate() {
            let bytes = placed[table];
            if bytes > 0 {
                recent.reach(bytes);
            }
            recent.end_frame();
            // A storage binding grows to the largest table a frame placed;
            // far above recent frames it goes back, and grows again on
            // demand, so new generations open at what frames now place.
            if self.bindings[table] > first[table]
                && far_above(self.bindings[table], recent, first[table], self.upload)
            {
                let floor = recent.value().max(first[table]);
                self.bindings[table] = floor
                    .next_power_of_two()
                    .min(self.max_storage_binding)
                    .max(floor);
            }
        }
        if std::mem::take(&mut self.sealed)
            && let Some(pool) = &mut self.pool
        {
            let recent = &self.recent;
            let upload = self.upload;
            pool.recycle_frame(
                std::iter::from_fn(|| self.generations.pop()),
                |generation| !oversized(generation, recent, upload),
                MAX_POOLED_GENERATIONS,
                &mut self.requests,
            );
            return;
        }
        if self.generations.is_empty() {
            self.trim_pool();
            return;
        }
        let last_oversized = self
            .generations
            .last()
            .is_some_and(|generation| oversized(generation, &self.recent, self.upload));
        let kept = usize::from(!last_oversized);
        let cut = self.generations.len() - kept;
        for generation in self.generations.drain(..cut) {
            for buffer in generation.buffers {
                crate::retired::retire_buffer(buffer);
            }
        }
        for generation in &mut self.generations {
            generation.clear(&self.recent);
        }
    }
    pub(crate) fn trim_idle(&mut self) {
        for recent in &mut self.recent {
            recent.end_frame();
        }
        self.trim_pool();
    }

    fn trim_pool(&mut self) {
        let recent = &self.recent;
        let upload = self.upload;
        if let Some(pool) = &mut self.pool {
            pool.trim_idle_retaining(MAX_POOLED_GENERATIONS, |generation| {
                !oversized(generation, recent, upload)
            });
        }
    }
}

// The binding sizes an arena starts with: zero for record vertex buffers
// (not in the bind group), one element a table for storage bindings, which
// grow with the tables, and the fixed windows of uniform ones.
fn first_bindings(mode: RunBufferMode) -> [u64; BUFFER_COUNT] {
    std::array::from_fn(|index| {
        let elements = if mode.storage {
            UNIFORM_CHUNKS[index].min(1)
        } else {
            UNIFORM_CHUNKS[index]
        };
        (elements * ELEMENT_SIZES[index]) as u64
    })
}

fn bytes(size: u64) -> usize {
    usize::try_from(size).unwrap_or(usize::MAX)
}

// Whether `generation` holds more than four times what `recent` frames
// placed in one of its tables, past the size a table opens at.
#[inline(never)]
fn oversized(
    generation: &ArenaGeneration,
    recent: &[RecentPeak; BUFFER_COUNT],
    upload: UploadMode,
) -> bool {
    let factor = match upload {
        UploadMode::Copied => 4,
        UploadMode::Mapped(_) => 2,
    };
    (0..BUFFER_COUNT).any(|table| {
        let least = ((INITIAL_ARENA_CAPACITIES[table] * ELEMENT_SIZES[table])
            .max(bytes(crate::frame_graph::MIN_UPLOAD_BUFFER_BYTES))) as u64;
        let cap = generation.capacities[table];
        cap > factor * least && cap > factor * recent[table].value()
    })
}

// Whether `size` lies above the shrink factor times what `recent` frames placed
// (2x for mapped multi-buffered arenas, 4x for copied arenas), and that factor
// times `least`.
fn far_above(size: u64, recent: &RecentPeak, least: u64, upload: UploadMode) -> bool {
    let factor = match upload {
        UploadMode::Copied => 4,
        UploadMode::Mapped(_) => 2,
    };
    size > factor * recent.value().max(least)
}
