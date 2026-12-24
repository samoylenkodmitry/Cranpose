#[cfg(any(target_arch = "wasm32", test))]
use crate::idle_pool::RecentPeak;

const STAGING_CHUNK_BYTES: u64 = 256 * 1024;
const SHRINK_FACTOR: u64 = 4;
const BURST_WINDOW_FRAMES: u32 = 30;

#[derive(Default)]
pub(crate) struct BufferUploads {
    belt: Option<wgpu::util::StagingBelt>,
    before_passes: Option<wgpu::CommandEncoder>,
    frame_bytes: u64,
    retained_workload: u64,
    window_peak: u64,
    window_frames: u32,
    belt_unfinished: bool,
    belt_unrecalled: bool,
    #[cfg(any(target_arch = "wasm32", test))]
    queued: QueuedWrites,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default)]
pub(crate) struct QueuedWrites {
    batched: bool,
    // The frame's bytes: the blocks that are full, then the one that takes more.
    full: Vec<Vec<u8>>,
    open: Vec<u8>,
    copies: Vec<QueuedCopy>,
    buffer: Option<wgpu::Buffer>,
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
    fn staged(&self) -> u64 {
        self.full
            .iter()
            .chain([&self.open])
            .map(|block| block.len() as u64)
            .sum()
    }

    // A frame opens its block with room for what recent frames staged and a
    // quarter more. One that outgrows it opens another as large as all it staged
    // so far: a block that grew would copy what it holds, and a screen's first
    // frame stages megabytes.
    #[cold]
    #[inline(never)]
    fn open_block(&mut self, len: usize) {
        let recent = self.recent.value();
        let room = self.staged().max(len as u64).max(recent + recent / 4);
        let room = usize::try_from(align_up(room, STAGING_CHUNK_BYTES)).unwrap_or(len);
        let filled = std::mem::replace(&mut self.open, Vec::with_capacity(room));
        if !filled.is_empty() {
            self.full.push(filled);
        }
    }

    fn clear(&mut self) {
        self.full.clear();
        self.open.clear();
        self.copies.clear();
    }

    pub(crate) fn stage(&mut self, destination: &wgpu::Buffer, offset: u64, bytes: &[u8]) -> u64 {
        if bytes.is_empty() {
            return 0;
        }
        let at = self.staged();
        if self.open.capacity() - self.open.len() < bytes.len() {
            self.open_block(bytes.len());
        }
        self.open.extend_from_slice(bytes);
        match self.copies.last_mut() {
            Some(last)
                if last.destination == *destination
                    && last.offset + last.len == offset
                    && last.at + last.len == at =>
            {
                last.len += bytes.len() as u64;
            }
            _ => self.copies.push(QueuedCopy {
                destination: destination.clone(),
                offset,
                at,
                len: bytes.len() as u64,
            }),
        }
        bytes.len() as u64
    }

    pub(crate) fn flush(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        if self.copies.is_empty() {
            return;
        }
        let len = self.staged();
        self.recent.reach(len);
        self.recent.end_frame();
        let recent = align_up(self.recent.value(), STAGING_CHUNK_BYTES);
        let most = recent * 2;
        let fits = self
            .buffer
            .as_ref()
            .is_some_and(|buffer| (len..=most).contains(&buffer.size()));
        if !fits {
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Frame Queued Writes"),
                size: recent,
                usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let Some(buffer) = self.buffer.as_ref() else {
            return;
        };
        let mut at = 0;
        for block in self.full.iter().chain([&self.open]) {
            queue.write_buffer(buffer, at, block);
            at += block.len() as u64;
        }
        for copy in self.copies.drain(..) {
            encoder.copy_buffer_to_buffer(
                buffer,
                copy.at,
                &copy.destination,
                copy.offset,
                copy.len,
            );
        }
        if !self.full.is_empty() || self.open.capacity() as u64 > most {
            self.open = Vec::new();
        }
        self.clear();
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
    pub(crate) fn batch_queued(&mut self, batched: bool) {
        self.queued.batched = batched;
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn flush_queued(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.queued.copies.is_empty() {
            return;
        }
        let Self {
            before_passes,
            queued,
            ..
        } = self;
        queued.flush(device, queue, before_passes_in(before_passes, device));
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
        self.queued.clear();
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
    }

    pub(crate) fn trim_idle(&mut self) {
        if !self.belt_unfinished && !self.belt_unrecalled {
            self.belt = None;
            self.retained_workload = 0;
            self.window_peak = 0;
            self.window_frames = 0;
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
        if belt.queued.batched {
            return belt.queued.stage(destination, offset, bytes);
        }
        if bytes.is_empty() {
            return 0;
        }
        self.write_buffer(destination, offset, bytes);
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

#[cfg(test)]
#[path = "tests/buffer_uploads_tests.rs"]
mod tests;
