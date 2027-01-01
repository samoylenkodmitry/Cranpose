use super::STAGING_CHUNK_BYTES;

pub(super) const BULK_UPLOAD_BYTES: usize = 2 * 1024 * 1024;
const SHRINK_FACTOR: u64 = 4;
const BURST_WINDOW_FRAMES: u32 = 30;

// Writes that wait in mapped memory for the copies of an encoder.
#[derive(Default)]
pub(super) struct StagedWrites {
    belt: Option<wgpu::util::StagingBelt>,
    frame_bytes: u64,
    retained_workload: u64,
    window_peak: u64,
    window_frames: u32,
    unfinished: bool,
    unrecalled: bool,
    bulk_phase: BulkUploadPhase,
}

#[derive(Clone, Copy, Default)]
enum BulkUploadPhase {
    #[default]
    Idle,
    BurstFrame,
    AfterBulk,
    SustainedFrame,
}

impl BulkUploadPhase {
    // Only an isolated burst takes the one-shot staging path; consecutive
    // heavy frames stay on the belt so its chunks are reused instead of
    // allocating and freeing a large buffer every frame.
    fn take_bulk(&mut self) -> bool {
        match *self {
            Self::Idle | Self::BurstFrame => {
                *self = Self::BurstFrame;
                true
            }
            Self::AfterBulk | Self::SustainedFrame => {
                *self = Self::SustainedFrame;
                false
            }
        }
    }

    fn end_frame(&mut self) {
        *self = match *self {
            Self::Idle | Self::AfterBulk => Self::Idle,
            Self::BurstFrame | Self::SustainedFrame => Self::AfterBulk,
        };
    }
}

impl StagedWrites {
    // Copies `bytes` through `encoder` to their place, a buffer and an offset
    // in it. Returns how many it wrote.
    pub(super) fn write(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        (destination, offset): (&wgpu::Buffer, u64),
        bytes: &[u8],
    ) -> u64 {
        if bytes.len() >= BULK_UPLOAD_BYTES
            && (bytes.len() as u64).is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
            && offset.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
            && self.bulk_phase.take_bulk()
        {
            return write_bulk(device, encoder, destination, offset, bytes);
        }
        let belt = self.belt.get_or_insert_with(|| {
            wgpu::util::StagingBelt::new(device.clone(), STAGING_CHUNK_BYTES)
        });
        const ALIGNMENT: wgpu::BufferSize = match wgpu::BufferSize::new(wgpu::COPY_BUFFER_ALIGNMENT)
        {
            Some(size) => size,
            None => unreachable!(),
        };
        // A write larger than a chunk would get a chunk of its own size,
        // which later writes of other sizes rarely fit: the belt kept every
        // such chunk, so pieces of one chunk keep all chunks reusable.
        let mut piece_offset = offset;
        let mut written = 0u64;
        for piece in bytes.chunks(STAGING_CHUNK_BYTES as usize) {
            let Some(size) = wgpu::BufferSize::new(piece.len() as u64) else {
                continue;
            };
            let slice = belt.allocate(size, ALIGNMENT);
            // A lost or destroyed device yields an invalid staging buffer whose
            // mapped range returns `Err`; skip the copy so the frame reports
            // the device failure instead of panicking inside `StagingBelt`.
            let Ok(mut mapped) = slice.get_mapped_range_mut() else {
                break;
            };
            mapped.copy_from_slice(piece);
            drop(mapped);
            encoder.copy_buffer_to_buffer(
                slice.buffer(),
                slice.offset(),
                destination,
                piece_offset,
                size.get(),
            );
            piece_offset += size.get();
            written += size.get();
        }
        if written > 0 {
            self.unfinished = true;
            self.unrecalled = true;
        }
        self.frame_bytes += written;
        written
    }

    pub(super) fn finish(&mut self) {
        if self.unfinished {
            self.unfinished = false;
            if let Some(belt) = &mut self.belt {
                belt.finish();
            }
        }
    }

    pub(super) fn recall(&mut self) {
        if self.unrecalled {
            self.unrecalled = false;
            if let Some(belt) = &mut self.belt {
                belt.recall();
            }
        }
    }

    pub(super) fn end_frame(&mut self) {
        self.finish();
        self.recall();
        self.bulk_phase.end_frame();
        let written = std::mem::take(&mut self.frame_bytes);
        // A small upload still needs one whole chunk. Only larger
        // workloads can give back storage while writes continue.
        if written.max(self.retained_workload) <= STAGING_CHUNK_BYTES {
            if written == 0 && self.belt.is_some() {
                self.belt = None;
            }
            return;
        }
        self.window_peak = self.window_peak.max(written);
        self.window_frames = self.window_frames.saturating_add(1);
        if written.saturating_mul(SHRINK_FACTOR) < self.retained_workload {
            self.belt = None;
            self.retained_workload = written;
            self.window_peak = 0;
            self.window_frames = 0;
        } else if self.window_frames >= BURST_WINDOW_FRAMES {
            if self.retained_workload > STAGING_CHUNK_BYTES * 2
                && self.window_peak.saturating_mul(2) < self.retained_workload
            {
                self.belt = None;
                self.retained_workload = self.window_peak;
            } else {
                self.retained_workload = self.retained_workload.max(self.window_peak);
            }
            self.window_peak = 0;
            self.window_frames = 0;
        } else {
            self.retained_workload = self.retained_workload.max(written);
        }
    }

    pub(super) fn trim_idle(&mut self) {
        if !self.unfinished && !self.unrecalled {
            *self = Self::default();
        }
    }
}

#[cold]
#[inline(never)]
fn write_bulk(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    destination: &wgpu::Buffer,
    offset: u64,
    bytes: &[u8],
) -> u64 {
    let size = bytes.len() as u64;
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Frame Bulk Upload Staging"),
        size,
        usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: true,
    });
    // A lost or destroyed device yields an invalid staging buffer whose
    // mapped range returns `Err`; skip the copy so the frame reports
    // the device failure instead of panicking.
    let Ok(mut mapped) = staging.slice(..).get_mapped_range_mut() else {
        crate::retired::retire_buffer(staging);
        return 0;
    };
    mapped.copy_from_slice(bytes);
    drop(mapped);
    staging.unmap();
    encoder.copy_buffer_to_buffer(&staging, 0, destination, offset, size);
    crate::retired::retire_buffer(staging);
    size
}
