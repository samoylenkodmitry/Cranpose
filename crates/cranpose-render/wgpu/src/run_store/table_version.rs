// One copy of a stored run's tables on the GPU, and what writes it.

use cranpose_ui_graphics::RecordTables;

use super::{
    BODY_BUFFER, BRUSH_BUFFER, CURVE_BUFFER, ELEMENT_SIZES, EmptyRunTables, PLACEMENT_BUFFER,
    STOP_BUFFER, STORED_TABLES, StoredTables, UPLOAD_CHUNK_BYTES, segment_holds_arcs,
    table_update::TableUpdate,
};
use crate::{
    arc_trig_fill::{ArcTrigFill, TrigBindings},
    frame_graph::{
        FrameCommandRecorder, FrameCommandStats, MappedBuffers, TEST_READBACK, UploadMode,
        align_u64_to, write_mapped,
    },
};

// What making and writing a stored run's tables takes from the store.
pub(super) struct StoreContext<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) layout: &'a wgpu::BindGroupLayout,
    pub(super) upload: UploadMode,
    pub(super) empty: &'a EmptyRunTables,
    pub(super) alignment: u64,
    pub(super) trig_fill: Option<&'a ArcTrigFill>,
}

// One copy of a stored run's tables, each at an aligned offset of one
// buffer, and the bind group over its brushes and stops.
pub(super) struct TableVersion {
    buffer: wgpu::Buffer,
    offsets: [u64; STORED_TABLES],
    capacities: [usize; STORED_TABLES],
    bind_group: wgpu::BindGroup,
    trig_fill: Option<TrigBindings>,
    // Whether curves of arcs were written since the fill last ran over them.
    owes_trig: bool,
    // The run's update whose bytes it holds.
    pub(super) held: u64,
}

impl MappedBuffers for TableVersion {
    fn mapped_buffers(&self) -> &[wgpu::Buffer] {
        std::slice::from_ref(&self.buffer)
    }
}

#[derive(Clone, Copy)]
pub(super) enum CapacityGrowth {
    Exact,
    Headroom,
}

impl TableVersion {
    // Tables for `needed` elements, mapped from the start in the mapped
    // mode; an empty brush or stop table binds the empty stand-in.
    pub(super) fn new(
        context: &StoreContext<'_>,
        needed: [usize; STORED_TABLES],
        growth: CapacityGrowth,
    ) -> Self {
        let capacities = std::array::from_fn(|index| stored_capacity(needed[index], growth));
        let mut offsets = [0; STORED_TABLES];
        let mut end = 0;
        for index in 0..STORED_TABLES {
            offsets[index] = align_u64_to(end, context.alignment);
            end = offsets[index] + (ELEMENT_SIZES[index] * capacities[index]) as u64;
        }
        let buffer = context.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Stored Run Tables"),
            size: align_u64_to(end.max(1), wgpu::COPY_BUFFER_ALIGNMENT),
            usage: context
                .upload
                .writable(wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE | TEST_READBACK),
            mapped_at_creation: context.upload == UploadMode::Mapped,
        });
        let region = |index: usize| {
            if capacities[index] == 0 {
                context.empty.buffer(index).as_entire_binding()
            } else {
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: offsets[index],
                    size: wgpu::BufferSize::new((ELEMENT_SIZES[index] * capacities[index]) as u64),
                })
            }
        };
        let bind_group = context
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Run Tables Bind Group"),
                layout: context.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: region(BRUSH_BUFFER),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: region(STOP_BUFFER),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: context.empty.buffer(PLACEMENT_BUFFER).as_entire_binding(),
                    },
                ],
            });
        Self {
            buffer,
            offsets,
            capacities,
            bind_group,
            trig_fill: None,
            owes_trig: false,
            held: 0,
        }
    }

    pub(super) fn holds(&self, needed: [usize; STORED_TABLES]) -> bool {
        self.capacities
            .iter()
            .zip(needed)
            .all(|(capacity, needed)| *capacity >= needed)
    }

    pub(super) fn bytes(&self) -> usize {
        self.buffer.size() as usize
    }

    pub(super) fn bound(&self) -> StoredTables {
        StoredTables {
            buffer: self.buffer.clone(),
            records: [self.offsets[BODY_BUFFER], self.offsets[CURVE_BUFFER]].map(|offset| {
                u32::try_from(offset).expect("a stored run's tables fit u32 offsets")
            }),
            bind_group: self.bind_group.clone(),
        }
    }

    // Fills the trig rows of the version's `rows` records where arcs were
    // written since it last did. While the fill compiles they stay owed to
    // the first frame that draws the run with it.
    pub(super) fn settle_trig(
        &mut self,
        recorder: &mut impl FrameCommandRecorder,
        fill: &ArcTrigFill,
        rows: usize,
    ) {
        if !self.owes_trig || fill.compiling() {
            return;
        }
        self.owes_trig = false;
        let (buffer, offsets, capacity) =
            (&self.buffer, self.offsets, self.capacities[BODY_BUFFER]);
        let bindings = self.trig_fill.get_or_insert_with(|| {
            fill.bind(
                (buffer, offsets[BODY_BUFFER]),
                (buffer, offsets[CURVE_BUFFER]),
                capacity as u64,
            )
        });
        let mut pass = recorder.begin_compute_pass("Stored Run Arc Trig Fill");
        fill.dispatch(&mut pass, bindings, rows as u32);
    }
}

// Which bytes of each table a version takes.
#[derive(Clone, Copy)]
pub(super) enum Writes<'a> {
    // All of them: the version holds nothing yet.
    Whole,
    // Those that differ from the previous tables, which it holds.
    Changed,
    // The chunks a later update than the one it holds changed.
    Since(&'a [Vec<u64>; STORED_TABLES], u64),
}

// Writes `update` into `version` as `writes` says: through ordered copies
// in the copied mode, into the mapped buffer in the mapped mode, which
// is then unmapped for the frame's draws. The version owes the trig rows of
// arc records whose curves were written.
pub(super) fn write_version(
    context: &StoreContext<'_>,
    recorder: &mut impl FrameCommandRecorder,
    version: &mut TableVersion,
    update: &TableUpdate<'_>,
    writes: Writes<'_>,
) -> FrameCommandStats {
    let mut stats = FrameCommandStats::default();
    let mut curves_written = false;
    for table in 0..STORED_TABLES {
        let bytes = update.bytes(table);
        let buffer = &version.buffer;
        let base = version.offsets[table];
        let mut write = |range: std::ops::Range<usize>| {
            curves_written |= table == CURVE_BUFFER;
            let offset = base + range.start as u64;
            stats += match context.upload {
                UploadMode::Copied => {
                    recorder.stage_buffer_copy(context.device, buffer, offset, &bytes[range])
                }
                UploadMode::Mapped => write_mapped(buffer, offset, &bytes[range]),
            };
        };
        match writes {
            Writes::Whole if !bytes.is_empty() => write(0..bytes.len()),
            Writes::Whole => {}
            Writes::Changed => update.changes(table, write),
            Writes::Since(stamps, held) => stale_ranges(&stamps[table], held, bytes.len(), write),
        }
    }
    if context.upload == UploadMode::Mapped {
        version.buffer.unmap();
    }
    version.owes_trig |=
        context.trig_fill.is_some() && curves_written && tables_hold_arcs(update.tables);
    stats
}

// Calls `stale` with the byte ranges of a table of `len` bytes whose
// chunks changed in an update after `held`, joined when adjacent.
fn stale_ranges(
    stamps: &[u64],
    held: u64,
    len: usize,
    mut stale: impl FnMut(std::ops::Range<usize>),
) {
    let mut chunk = 0;
    while chunk < stamps.len() {
        if stamps[chunk] <= held {
            chunk += 1;
            continue;
        }
        let from = chunk;
        while chunk < stamps.len() && stamps[chunk] > held {
            chunk += 1;
        }
        let range = from * UPLOAD_CHUNK_BYTES..(chunk * UPLOAD_CHUNK_BYTES).min(len);
        if !range.is_empty() {
            stale(range);
        }
    }
}

// The elements each of a stored run's tables holds for `tables`: none
// for an empty brush or stop table.
pub(super) fn stored_needs(tables: &RecordTables) -> [usize; STORED_TABLES] {
    [
        tables.shapes.len().max(1),
        tables.shapes.len().max(1),
        tables.brushes().len(),
        tables.stops().len(),
    ]
}

// The elements a stored run's table takes for `needed`, in whole groups of 16.
// Initial allocations and mapped versions fit exact demand so static runs hold
// no unused quarter-capacity padding; copied runs that actually grow take 25%
// headroom so small increments keep their buffer.
fn stored_capacity(needed: usize, growth: CapacityGrowth) -> usize {
    match growth {
        CapacityGrowth::Exact => needed.next_multiple_of(16),
        CapacityGrowth::Headroom => (needed + needed / 4).next_multiple_of(16),
    }
}

fn tables_hold_arcs(tables: &RecordTables) -> bool {
    tables.segments.iter().any(segment_holds_arcs)
}
