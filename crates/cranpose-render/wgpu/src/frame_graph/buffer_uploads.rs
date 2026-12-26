use super::belt::Belt;
#[cfg(any(target_arch = "wasm32", test))]
use crate::idle_pool::RecentPeak;

const STAGING_CHUNK_BYTES: u64 = 256 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const BULK_UPLOAD_BYTES: usize = 2 * 1024 * 1024;
const SHRINK_FACTOR: u64 = 4;
const BURST_WINDOW_FRAMES: u32 = 30;
// Chrome passes a write of more than this through shared memory of its own.
#[cfg(any(target_arch = "wasm32", test))]
const SHARED_WRITE_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct BufferUploads {
    belt: Option<Belt>,
    before_passes: Option<wgpu::CommandEncoder>,
    frame_bytes: u64,
    retained_workload: u64,
    window_peak: u64,
    window_frames: u32,
    belt_unfinished: bool,
    belt_unrecalled: bool,
    #[cfg(not(target_arch = "wasm32"))]
    bulk_phase: BulkUploadPhase,
    #[cfg(any(target_arch = "wasm32", test))]
    queued: QueuedWrites,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Default)]
enum BulkUploadPhase {
    #[default]
    Idle,
    BurstFrame,
    AfterBulk,
    SustainedFrame,
}

#[cfg(not(target_arch = "wasm32"))]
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

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
struct QueuedWrites {
    // The device of a page whose frames gather their writes.
    device: Option<wgpu::Device>,
    // The bytes that wait for their copy to the GPU. A block never grows, as it
    // would copy what it holds: a screen's first frame writes megabytes.
    block: Vec<u8>,
    // The frame's gathered writes, those of the blocks before included.
    copies: Vec<QueuedCopy>,
    // How many of them the encoder copies into place already.
    encoded: usize,
    buffer: Option<wgpu::Buffer>,
    // What this frame flushed so far.
    flushed: u64,
    recent: RecentPeak,
}

#[cfg(any(target_arch = "wasm32", test))]
struct QueuedCopy {
    destination: wgpu::Buffer,
    offset: u64,
    at: u64,
    len: u64,
}

#[cfg(any(target_arch = "wasm32", test))]
impl QueuedWrites {
    fn stage(&mut self, destination: &wgpu::Buffer, offset: u64, bytes: &[u8]) {
        let at = self.block.len() as u64;
        let len = bytes.len() as u64;
        self.block.extend_from_slice(bytes);
        match self.copies.last_mut() {
            Some(last)
                if last.destination == *destination
                    && last.offset + last.len == offset
                    && last.at + last.len == at =>
            {
                last.len += len;
            }
            _ => self.copies.push(QueuedCopy {
                destination: destination.clone(),
                offset,
                at,
                len,
            }),
        }
    }

    // Whether a write can go to its place by itself, with no copy of its bytes
    // in a block and in a buffer of that size. It lands ahead of the copies of
    // the frame, so none of them may write there too.
    fn lands_alone(&self, destination: &wgpu::Buffer, offset: u64, len: u64) -> bool {
        len > SHARED_WRITE_BYTES
            && !self.copies.iter().any(|copy| {
                copy.offset < offset + len
                    && offset < copy.offset + copy.len
                    && copy.destination == *destination
            })
    }
}

#[cfg(any(target_arch = "wasm32", test))]
fn align_up(value: u64, step: u64) -> u64 {
    value.div_ceil(step).max(1) * step
}

impl BufferUploads {
    pub(crate) fn write(
        &mut self,
        device: &wgpu::Device,
        encoder: Option<&mut wgpu::CommandEncoder>,
        destination: &wgpu::Buffer,
        offset: u64,
        bytes: &[u8],
    ) -> u64 {
        if bytes.is_empty() {
            return 0;
        }
        let encoder = encoder.unwrap_or_else(|| before_passes_in(&mut self.before_passes, device));
        #[cfg(not(target_arch = "wasm32"))]
        if bytes.len() >= BULK_UPLOAD_BYTES
            && (bytes.len() as u64).is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
            && offset.is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT)
            && self.bulk_phase.take_bulk()
        {
            return write_bulk(device, encoder, destination, offset, bytes);
        }
        let belt = self
            .belt
            .get_or_insert_with(|| Belt::new(device, STAGING_CHUNK_BYTES));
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
            self.belt_unfinished = true;
            self.belt_unrecalled = true;
        }
        self.frame_bytes += written;
        written
    }

    pub(crate) fn before_passes(&mut self, device: &wgpu::Device) -> &mut wgpu::CommandEncoder {
        before_passes_in(&mut self.before_passes, device)
    }

    pub(crate) fn take_before_passes(&mut self) -> Option<wgpu::CommandEncoder> {
        self.before_passes.take()
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn batch_queued(&mut self, device: Option<wgpu::Device>) {
        self.queued.device = device;
    }

    // Copies the writes that the frame gathered into place, ahead of its passes.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn flush_queued(&mut self, queue: &wgpu::Queue) {
        self.flush_block(queue);
        let queued = &mut self.queued;
        queued.recent.reach(std::mem::take(&mut queued.flushed));
        queued.recent.end_frame();
        queued.copies.clear();
        queued.encoded = 0;
        let recent = align_up(queued.recent.value(), STAGING_CHUNK_BYTES);
        if !(recent..=recent * 2).contains(&(queued.block.capacity() as u64)) {
            queued.block = Vec::new();
            if let Some(buffer) = queued.buffer.take() {
                crate::retired::retire_buffer(buffer);
            }
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    fn flush_block(&mut self, queue: &wgpu::Queue) {
        let queued = &mut self.queued;
        let Some(device) = &queued.device else {
            return;
        };
        if queued.encoded == queued.copies.len() {
            return;
        }
        let len = queued.block.len() as u64;
        queued.flushed += len;
        let buffer = match queued.buffer.take() {
            Some(buffer) if buffer.size() >= len => buffer,
            outgrown => {
                if let Some(buffer) = outgrown {
                    crate::retired::retire_buffer(buffer);
                }
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Frame Queued Writes"),
                    size: align_up(len, STAGING_CHUNK_BYTES),
                    usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            }
        };
        queue.write_buffer(&buffer, 0, &queued.block);
        queued.block.clear();
        let encoder = before_passes_in(&mut self.before_passes, device);
        for copy in &queued.copies[queued.encoded..] {
            encoder.copy_buffer_to_buffer(
                &buffer,
                copy.at,
                &copy.destination,
                copy.offset,
                copy.len,
            );
        }
        queued.encoded = queued.copies.len();
        queued.buffer = Some(buffer);
    }

    // Opens a block with room for what recent frames wrote and a quarter more,
    // or for as much as this frame wrote before.
    #[cfg(any(target_arch = "wasm32", test))]
    #[cold]
    #[inline(never)]
    fn open_block(&mut self, queue: &wgpu::Queue, len: usize) {
        self.flush_block(queue);
        let queued = &mut self.queued;
        // The frame's submit reads the buffer of the block before.
        if let Some(buffer) = queued.buffer.take() {
            crate::retired::retire_buffer(buffer);
        }
        let recent = queued.recent.value();
        let room = queued.flushed.max(len as u64).max(recent + recent / 4);
        let room = usize::try_from(align_up(room, STAGING_CHUNK_BYTES)).unwrap_or(len);
        queued.block = Vec::with_capacity(room);
    }

    pub(crate) fn finish(&mut self) {
        if self.belt_unfinished {
            self.belt_unfinished = false;
            if let Some(belt) = &mut self.belt {
                belt.finish();
            }
        }
    }

    pub(crate) fn recall(&mut self) {
        if self.belt_unrecalled {
            self.belt_unrecalled = false;
            if let Some(belt) = &mut self.belt {
                belt.recall();
            }
        }
    }

    pub(crate) fn reset(&mut self) {
        self.before_passes = None;
        #[cfg(any(target_arch = "wasm32", test))]
        {
            self.queued.block.clear();
            self.queued.copies.clear();
            self.queued.encoded = 0;
            self.queued.flushed = 0;
        }
        self.finish();
        self.recall();
        self.window_peak = self.window_peak.max(self.frame_bytes);
        self.window_frames = self.window_frames.saturating_add(1);
        if self.frame_bytes.saturating_mul(SHRINK_FACTOR) < self.retained_workload {
            self.belt = None;
            self.retained_workload = self.frame_bytes;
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
            self.retained_workload = self.retained_workload.max(self.frame_bytes);
        }
        self.frame_bytes = 0;
        #[cfg(not(target_arch = "wasm32"))]
        self.bulk_phase.end_frame();
    }

    pub(crate) fn trim_idle(&mut self) {
        if !self.belt_unfinished && !self.belt_unrecalled {
            self.belt = None;
            self.retained_workload = 0;
            self.window_peak = 0;
            self.window_frames = 0;
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.bulk_phase = BulkUploadPhase::Idle;
            }
        }
    }
}

/// What a frame's writes that land before its passes go through.
pub(crate) trait BeforePassWriter {
    /// Writes `bytes` at `offset` of `destination` for every pass of the
    /// frame's submit to read, and returns how many bytes it wrote.
    fn write_before_passes(
        &self,
        belt: &mut BufferUploads,
        destination: &wgpu::Buffer,
        offset: u64,
        bytes: &[u8],
    ) -> u64;
}

/// Through the staging belt, into the encoder the device makes for the
/// copies submitted ahead of the frame's passes.
impl BeforePassWriter for wgpu::Device {
    fn write_before_passes(
        &self,
        belt: &mut BufferUploads,
        destination: &wgpu::Buffer,
        offset: u64,
        bytes: &[u8],
    ) -> u64 {
        belt.write(self, None, destination, offset, bytes)
    }
}

/// Through the queue, whose writes land before every command buffer of its
/// next submit. The web's frame encoder writes so. On the web a mapped belt
/// chunk is a JS `ArrayBuffer`: each write copies wasm memory into it, and
/// the unmap copies it again, while `writeBuffer` reads the bytes from wasm
/// memory once. In a browser's WebGPU the frame's writes are gathered into
/// one, which [`BufferUploads::flush_queued`] copies into place ahead of the
/// frame's passes: Chrome passes a write of more than 4 MiB through shared
/// memory of its own at memory speed, while smaller writes take turns in its
/// command transfer buffer, where a frame's megabytes written in pieces cost
/// the page's thread milliseconds. WebGL copies into no index buffer from
/// another buffer, so there each write goes alone.
#[cfg(any(target_arch = "wasm32", test))]
impl BeforePassWriter for wgpu::Queue {
    fn write_before_passes(
        &self,
        belt: &mut BufferUploads,
        destination: &wgpu::Buffer,
        offset: u64,
        bytes: &[u8],
    ) -> u64 {
        if bytes.is_empty() {
            return 0;
        }
        if belt.queued.device.is_none() {
            self.write_buffer(destination, offset, bytes);
            return bytes.len() as u64;
        }
        let block = &belt.queued.block;
        if block.capacity() - block.len() < bytes.len() {
            if belt
                .queued
                .lands_alone(destination, offset, bytes.len() as u64)
            {
                self.write_buffer(destination, offset, bytes);
                return bytes.len() as u64;
            }
            belt.open_block(self, bytes.len());
        }
        belt.queued.stage(destination, offset, bytes);
        bytes.len() as u64
    }
}

fn before_passes_in<'a>(
    before_passes: &'a mut Option<wgpu::CommandEncoder>,
    device: &wgpu::Device,
) -> &'a mut wgpu::CommandEncoder {
    before_passes.get_or_insert_with(|| {
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Frame Buffer Uploads"),
        })
    })
}

#[cfg(not(target_arch = "wasm32"))]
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

#[cfg(test)]
#[path = "tests/buffer_uploads_tests.rs"]
mod tests;
