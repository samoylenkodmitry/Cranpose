// One set of the arena's buffers, and the chunks that a frame places in it.

use super::{
    ArenaUpload, BRUSH_BUFFER, BUFFER_COUNT, LABELS, PLACEMENT_BUFFER, RunBufferMode, STOP_BUFFER,
    buffer_usage,
};
use crate::{
    arc_trig_fill::TrigBindings,
    frame_graph::{FrameCommandStats, MappedBuffers, UploadMode, write_mapped_parts},
    idle_pool::RecentPeak,
};

// Staged CPU staging buffers above this size drop when recent frames stay
// below a quarter of their capacity.
const MIN_STAGED_SHRINK_BYTES: u64 = 4096;

pub(super) struct ArenaGeneration {
    pub(super) buffers: [wgpu::Buffer; BUFFER_COUNT],
    pub(super) capacities: [u64; BUFFER_COUNT],
    // The end of each table's placements this frame.
    pub(super) cursors: [u64; BUFFER_COUNT],
    // A copied generation's tables this frame, written when it is staged.
    pub(super) staged: [Vec<u8>; BUFFER_COUNT],
    // The binding sizes its bind group covers.
    pub(super) bindings: [u64; BUFFER_COUNT],
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) arcs: bool,
    pub(super) trig_fill: Option<TrigBindings>,
}

impl MappedBuffers for ArenaGeneration {
    fn mapped_buffers(&self) -> &[wgpu::Buffer] {
        &self.buffers
    }
}

impl ArenaGeneration {
    pub(super) fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        (mode, upload): (RunBufferMode, UploadMode),
        capacities: [u64; BUFFER_COUNT],
        bindings: [u64; BUFFER_COUNT],
    ) -> Self {
        let buffers = std::array::from_fn(|index| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(LABELS[index]),
                size: capacities[index],
                usage: upload.writable(buffer_usage(mode, index)),
                mapped_at_creation: upload.is_mapped(),
            })
        });
        let bind_group = Self::bind(device, layout, &buffers, bindings);
        Self {
            buffers,
            capacities,
            cursors: [0; BUFFER_COUNT],
            staged: Default::default(),
            bindings,
            bind_group,
            arcs: false,
            trig_fill: None,
        }
    }

    pub(super) fn bind(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        buffers: &[wgpu::Buffer; BUFFER_COUNT],
        bindings: [u64; BUFFER_COUNT],
    ) -> wgpu::BindGroup {
        let entries =
            [(1, BRUSH_BUFFER), (2, STOP_BUFFER), (3, PLACEMENT_BUFFER)].map(|(binding, index)| {
                wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &buffers[index],
                        offset: 0,
                        size: wgpu::BufferSize::new(bindings[index]),
                    }),
                }
            });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Run Arena Bind Group"),
            layout,
            entries: &entries,
        })
    }

    pub(super) fn holds(&self, bytes: [u64; BUFFER_COUNT]) -> bool {
        self.capacities
            .iter()
            .zip(bytes)
            .all(|(capacity, bytes)| *capacity >= bytes)
    }

    pub(super) fn placed(&self) -> bool {
        self.cursors.iter().any(|cursor| *cursor > 0)
    }

    pub(super) fn rebind(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        bindings: [u64; BUFFER_COUNT],
    ) {
        self.bind_group = Self::bind(device, layout, &self.buffers, bindings);
        self.bindings = bindings;
    }

    // Places what `table`'s buffer takes of `tables` at `offset`: staged for
    // the frame's copy, or written where the buffer is mapped.
    pub(super) fn write(
        &mut self,
        table: usize,
        offset: u64,
        tables: &ArenaUpload<'_>,
        upload: UploadMode,
    ) -> FrameCommandStats {
        let (len, parts) = (tables.len(table), tables.parts(table));
        self.cursors[table] = offset + len as u64;
        match upload {
            UploadMode::Copied => {
                let staged = &mut self.staged[table];
                staged.resize(offset as usize, 0);
                staged.reserve(len);
                parts.for_each(|part| staged.extend_from_slice(part));
                FrameCommandStats::default()
            }
            UploadMode::Mapped(_) => write_mapped_parts(&self.buffers[table], offset, len, parts),
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    pub(super) fn write_bytes(
        &mut self,
        table: usize,
        offset: u64,
        bytes: &[u8],
        upload: UploadMode,
    ) -> FrameCommandStats {
        let len = bytes.len();
        self.cursors[table] = offset + len as u64;
        match upload {
            UploadMode::Copied => {
                let staged = &mut self.staged[table];
                let offset_usize = usize::try_from(offset).expect("arena offset fits usize");
                staged.resize(offset_usize, 0);
                staged.extend_from_slice(bytes);
                FrameCommandStats::default()
            }
            UploadMode::Mapped(_) => {
                crate::frame_graph::write_mapped(&self.buffers[table], offset, bytes)
            }
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    pub(super) fn write_slices<'a, T: bytemuck::Pod + 'a>(
        &mut self,
        table: usize,
        offset: u64,
        total_len: usize,
        upload: UploadMode,
        slices: impl Iterator<Item = &'a [T]>,
    ) -> FrameCommandStats {
        self.cursors[table] = offset + total_len as u64;
        if total_len == 0 {
            return FrameCommandStats::default();
        }
        match upload {
            UploadMode::Copied => {
                let staged = &mut self.staged[table];
                let offset_usize = usize::try_from(offset).expect("arena offset fits usize");
                staged.resize(offset_usize, 0);
                let needed =
                    usize::try_from(self.capacities[table]).expect("arena capacity fits usize");
                if staged.capacity() < needed {
                    staged.reserve(needed.saturating_sub(staged.len()));
                } else {
                    staged.reserve(total_len);
                }
                for slice in slices {
                    if !slice.is_empty() {
                        staged.extend_from_slice(bytemuck::cast_slice(slice));
                    }
                }
                FrameCommandStats::default()
            }
            UploadMode::Mapped(_) => crate::frame_graph::write_mapped_slices(
                &self.buffers[table],
                offset,
                total_len,
                &[],
                slices,
            ),
        }
    }

    // Opens the generation for a frame, dropping oversized staged buffers.
    pub(super) fn clear(&mut self, recent: &[RecentPeak; BUFFER_COUNT]) {
        self.arcs = false;
        self.cursors = [0; BUFFER_COUNT];
        for (staged, peak) in self.staged.iter_mut().zip(recent) {
            staged.clear();
            let cap = staged.capacity() as u64;
            if cap > MIN_STAGED_SHRINK_BYTES && peak.value().saturating_mul(4) < cap {
                *staged = Vec::new();
            }
        }
    }
}
