use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// Buffers the CPU writes while they are mapped and the GPU reads once they
/// are unmapped.
pub(crate) trait MappedBuffers {
    fn mapped_buffers(&self) -> &[wgpu::Buffer];
}

struct MapProgress {
    remaining: AtomicUsize,
    failed: AtomicBool,
}

/// Map requests of buffers a frame unmapped, sent once the frame is
/// submitted: a map completes when the GPU is done with every submit that
/// read the buffer.
#[derive(Default)]
pub(crate) struct MapRequests(Vec<(wgpu::Buffer, Arc<MapProgress>, super::MapsDrawnBuffers)>);

impl MapRequests {
    #[inline]
    pub(crate) fn recall(&mut self) {
        if self.0.is_empty() {
            return;
        }
        self.recall_pending();
    }

    fn recall_pending(&mut self) {
        while let Some((buffer, progress, _)) = self.0.pop() {
            buffer.map_async(wgpu::MapMode::Write, .., move |result| match result {
                Ok(()) => {
                    progress.remaining.fetch_sub(1, Ordering::Release);
                }
                Err(_) => progress.failed.store(true, Ordering::Release),
            });
        }
    }
}

use crate::idle_pool::IDLE_FRAMES;

// Triple-buffered floor matching `run_store::MAX_SPARE_VERSIONS`; deeper
// in-flight GPU pipelining stays pooled until `IDLE_FRAMES` keep surplus free.
pub(crate) const MAX_POOLED_GENERATIONS: usize = 3;

// More buffers than a surface's frames in flight: its acquire paces those
// first, so only frames drawn into textures, which nothing paces, wait on
// this many maps.
const MAX_GENERATIONS_MAPPING: usize = 2 * MAX_POOLED_GENERATIONS;

/// Items of mapped buffers out of use: free ones the CPU may write, and
/// ones waiting for their maps.
pub(crate) struct MappedPool<T> {
    free: Vec<T>,
    mapping: Vec<(T, Arc<MapProgress>)>,
    progress_pool: Vec<Arc<MapProgress>>,
    min_free: usize,
    idle_frames: u64,
    maps: super::MapsDrawnBuffers,
}

impl<T> MappedPool<T> {
    pub(super) fn new(maps: super::MapsDrawnBuffers) -> Self {
        Self {
            free: Vec::new(),
            mapping: Vec::new(),
            progress_pool: Vec::new(),
            min_free: usize::MAX,
            idle_frames: 0,
            maps,
        }
    }

    fn mode(&self) -> super::UploadMode {
        super::UploadMode::Mapped(self.maps)
    }
}

impl<T: MappedBuffers> MappedPool<T> {
    fn reset_idle_window(&mut self) {
        self.min_free = usize::MAX;
        self.idle_frames = 0;
    }

    fn note_free_after_take(&mut self) {
        if self.free.is_empty() {
            self.reset_idle_window();
        } else {
            self.min_free = self.min_free.min(self.free.len());
        }
    }

    fn trim_excess(&mut self, floor: usize) {
        self.min_free = self.min_free.min(self.free.len());
        if self.len() <= floor || self.free.is_empty() {
            self.reset_idle_window();
        } else if self.idle_frames >= IDLE_FRAMES {
            let excess = self.len() - floor;
            let drop_count = self.min_free.min(excess).min(self.free.len());
            self.free.truncate(self.free.len() - drop_count);
            self.reset_idle_window();
        } else {
            self.idle_frames = self.idle_frames.saturating_add(1);
        }
    }

    // Reconciles finished maps, keeps generations cycling while active GPU
    // batches drain the pool, and drops the sustained free surplus back to
    // `floor` total entries once `IDLE_FRAMES` consecutive frames keep spare
    // buffers above `floor`.
    pub(crate) fn retain_free(&mut self, mut keep_item: impl FnMut(&T) -> bool) {
        self.free.retain(|item| keep_item(item));
    }

    // Out of line, as `recycle_ring` is.
    #[inline(never)]
    pub(crate) fn recycle_frame(
        &mut self,
        items: impl IntoIterator<Item = T>,
        mut keep_item: impl FnMut(&T) -> bool,
        floor: usize,
        requests: &mut MapRequests,
    ) {
        self.collect();
        self.free.retain(|item| keep_item(item));
        for item in items {
            if keep_item(&item) {
                self.recycle(item, requests);
            }
        }
        self.trim_excess(floor);
    }

    pub(crate) fn trim_idle(&mut self, floor: usize) {
        if self.mapping.is_empty() && self.free.len() <= floor {
            return;
        }
        self.collect();
        self.trim_excess(floor);
    }

    pub(crate) fn trim_idle_retaining(
        &mut self,
        floor: usize,
        mut keep_item: impl FnMut(&T) -> bool,
    ) {
        if self.mapping.is_empty() && self.free.is_empty() {
            return;
        }
        self.collect();
        self.free.retain(|item| keep_item(item));
        self.trim_excess(floor);
    }

    pub(crate) fn recycle_bounded(&mut self, item: T, floor: usize, requests: &mut MapRequests) {
        self.recycle_frame(std::iter::once(item), |_| true, floor, requests);
    }

    fn take_progress(&mut self, buffer_count: usize) -> Arc<MapProgress> {
        while let Some(progress) = self.progress_pool.pop() {
            if Arc::strong_count(&progress) == 1 {
                progress.remaining.store(buffer_count, Ordering::Relaxed);
                progress.failed.store(false, Ordering::Relaxed);
                return progress;
            }
        }
        Arc::new(MapProgress {
            remaining: AtomicUsize::new(buffer_count),
            failed: AtomicBool::new(false),
        })
    }

    fn return_progress(&mut self, progress: Arc<MapProgress>) {
        if self.progress_pool.len() < MAX_GENERATIONS_MAPPING && Arc::strong_count(&progress) == 1 {
            self.progress_pool.push(progress);
        }
    }

    /// Takes back `item`, unmapped and read by the frame about to be
    /// submitted, and asks for its buffers once `requests` is recalled.
    pub(crate) fn recycle(&mut self, item: T, requests: &mut MapRequests) {
        let buffers = item.mapped_buffers();
        let progress = self.take_progress(buffers.len());
        let maps = self.maps;
        requests.0.extend(
            buffers
                .iter()
                .map(|buffer| (buffer.clone(), Arc::clone(&progress), maps)),
        );
        self.mapping.push((item, progress));
    }

    // The free item `choose` takes from the free ones, after a poll when
    // it takes none the first time and maps are pending.
    pub(crate) fn take(
        &mut self,
        device: &wgpu::Device,
        mut choose: impl FnMut(&mut Vec<T>) -> Option<T>,
    ) -> Option<T> {
        self.collect();
        let taken = choose(&mut self.free).or_else(|| {
            if self.mapping.is_empty() {
                return None;
            }
            self.poll(device);
            choose(&mut self.free)
        });
        self.note_free_after_take();
        taken
    }

    // Whether every item waits for its map and `limit` do: the GPU runs that
    // far behind the frames, and a frame now would make another item. Polls
    // the device once without waiting before it says so.
    fn behind(&mut self, device: &wgpu::Device, limit: usize) -> bool {
        if !self.free.is_empty() || self.mapping.len() < limit {
            return false;
        }
        self.collect();
        if !self.free.is_empty() || self.mapping.len() < limit {
            return false;
        }
        self.poll(device);
        self.free.is_empty() && self.mapping.len() >= limit
    }

    // Polls the device once without waiting and collects the maps it ran. A
    // failed poll leaves the maps pending; the device's error sentry reports
    // the loss.
    fn poll(&mut self, device: &wgpu::Device) {
        drop(device.poll(wgpu::PollType::Poll));
        self.collect();
    }

    #[inline]
    fn collect(&mut self) {
        if !self.mapping.is_empty() {
            self.collect_pending();
        }
    }

    // Out of line: `take` and `behind` collect twice each.
    #[inline(never)]
    fn collect_pending(&mut self) {
        let mut index = 0;
        while index < self.mapping.len() {
            let progress = &self.mapping[index].1;
            if progress.failed.load(Ordering::Acquire) {
                let (_, progress) = self.mapping.swap_remove(index);
                self.return_progress(progress);
            } else if progress.remaining.load(Ordering::Acquire) == 0 {
                let (item, progress) = self.mapping.swap_remove(index);
                self.return_progress(progress);
                self.free.push(item);
            } else {
                index += 1;
            }
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.free.len() + self.mapping.len()
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        self.free
            .iter()
            .chain(self.mapping.iter().map(|(item, _)| item))
    }

    pub(crate) fn clear(&mut self) {
        self.free.clear();
        self.mapping.clear();
        self.progress_pool.clear();
        self.min_free = usize::MAX;
        self.idle_frames = 0;
    }

    /// Drops the item waiting longest for its map.
    pub(crate) fn drop_oldest_mapping(&mut self) {
        if !self.mapping.is_empty() {
            self.mapping.remove(0);
        }
    }
}

/// Takes the largest of `free` that holds `fit` bytes, after dropping those
/// under half of it: they would not serve a frame like the last.
pub(crate) fn take_largest_fitting<T>(
    free: &mut Vec<T>,
    fit: u64,
    capacity: impl Fn(&T) -> u64,
) -> Option<T> {
    free.retain(|item| capacity(item) >= fit / 2);
    let largest = free
        .iter()
        .enumerate()
        .filter(|(_, item)| capacity(item) >= fit)
        .max_by_key(|(_, item)| capacity(item))
        .map(|(slot, _)| slot)?;
    Some(free.swap_remove(largest))
}

// Whether a buffer of `capacity` serves frames that stage `staged` bytes:
// it holds at most the shrink factor times them, counted in the steps of
// `MIN_UPLOAD_BUFFER_BYTES` a ring makes its buffers in, so a ring keeps the
// buffer it makes for such a frame's need.
pub(crate) fn ring_outlives_frame(capacity: u64, staged: u64, mode: super::UploadMode) -> bool {
    let limit = match mode {
        super::UploadMode::Copied => staged.saturating_mul(4),
        super::UploadMode::Mapped(_) => staged.saturating_add(staged / 2),
    };
    staged == 0 || capacity <= super::align_u64_to(limit, super::MIN_UPLOAD_BUFFER_BYTES)
}

pub(crate) fn mapped_open_capacity(
    generations: usize,
    span: u64,
    capacity: u64,
    frame_need: u64,
) -> u64 {
    (if generations == 0 { span } else { capacity }).max(frame_need)
}

pub(crate) struct UploadGeneration {
    pub(super) buffer: wgpu::Buffer,
    pub(super) capacity: u64,
    // The end of the generation's uploads so far.
    pub(super) cursor: u64,
    // Where the generation's bytes start in a staged ring's staging.
    pub(super) staged_at: usize,
    pub(super) bind_groups: [Option<wgpu::BindGroup>; super::UploadAllocatorId::COUNT],
}

impl MappedBuffers for UploadGeneration {
    fn mapped_buffers(&self) -> &[wgpu::Buffer] {
        std::slice::from_ref(&self.buffer)
    }
}

// Out of line: a device that copies its uploads maps nothing.
#[inline(never)]
pub(crate) fn recycle_ring(
    generations: &mut Vec<UploadGeneration>,
    keep: u64,
    chunks: &mut MappedPool<UploadGeneration>,
    requests: &mut MapRequests,
) {
    let mode = chunks.mode();
    chunks.collect();
    chunks.retain_free(|generation| ring_outlives_frame(generation.capacity, keep, mode));
    if generations.is_empty() {
        chunks.trim_excess(MAX_POOLED_GENERATIONS);
        return;
    }
    while let Some(generation) = generations.pop() {
        generation.buffer.unmap();
        if ring_outlives_frame(generation.capacity, keep, mode) {
            chunks.recycle(generation, requests);
        }
    }
    chunks.trim_excess(MAX_POOLED_GENERATIONS);
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the rings' map state beside the pool that tracks it"
)]
impl super::FrameUploadAllocators {
    // Whether a mapped ring's buffers all wait for the GPU, as many as
    // `MAX_GENERATIONS_MAPPING`: the frame about to start would make a new
    // one.
    pub(crate) fn behind_gpu(&mut self, device: &wgpu::Device) -> bool {
        self.rings.iter_mut().flatten().any(|ring| {
            ring.chunks
                .as_mut()
                .is_some_and(|chunks| chunks.behind(device, MAX_GENERATIONS_MAPPING))
        })
    }

    // The buffers the rings hold: in use, free and waiting for their maps.
    pub(crate) fn buffer_count(&self) -> u32 {
        let count: usize = self
            .rings
            .iter()
            .flatten()
            .map(|ring| ring.generations.len() + ring.chunks.as_ref().map_or(0, MappedPool::len))
            .sum();
        u32::try_from(count).unwrap_or(u32::MAX)
    }
}

pub(super) fn finish_upload_ring(ring: &mut super::UploadRing) {
    if ring.generations.is_empty() {
        ring.recent.end_frame();
        if let Some(chunks) = &mut ring.chunks {
            let (mode, keep) = (chunks.mode(), ring.recent.value());
            chunks.trim_idle_retaining(MAX_POOLED_GENERATIONS, |generation| {
                ring_outlives_frame(generation.capacity, keep, mode)
            });
        }
        if !ring.staging.is_empty() {
            ring.staging.clear();
        }
        ring.written = super::FrameCommandStats::default();
        return;
    }
    let staged = ring
        .generations
        .iter()
        .map(|generation| generation.cursor)
        .sum();
    match &mut ring.chunks {
        Some(chunks) => {
            if staged > 0 {
                ring.recent.reach(staged);
                ring.recent.end_frame();
                ring.last_total = staged;
                ring.frame_need =
                    super::align_u64_to(staged + staged / 4, super::MIN_UPLOAD_BUFFER_BYTES);
            }
            recycle_ring(
                &mut ring.generations,
                ring.recent.value(),
                chunks,
                &mut ring.requests,
            );
        }
        None => {
            if ring.generations.len() > 1 {
                let keep = ring.generations.len() - 1;
                ring.generations.drain(..keep);
            }
            if let Some(last) = ring.generations.last()
                && !ring_outlives_frame(last.capacity, staged, super::UploadMode::Copied)
            {
                ring.generations.clear();
            }
        }
    }
    reset_upload_ring(ring);
}

pub(super) fn reset_upload_ring(ring: &mut super::UploadRing) {
    if !ring.generations.is_empty() {
        if ring.generations.len() > 1 {
            let keep = ring.generations.len() - 1;
            ring.generations.drain(..keep);
        }
        for generation in &mut ring.generations {
            generation.cursor = 0;
            generation.staged_at = 0;
        }
    }
    if !ring.staging.is_empty() {
        ring.staging.clear();
    }
    ring.written = super::FrameCommandStats::default();
}

pub(super) fn trim_idle_rings(rings: &mut Option<[super::UploadRing; 3]>) {
    for ring in rings.iter_mut().flatten() {
        ring.recent.end_frame();
        if let Some(chunks) = &mut ring.chunks {
            let (mode, keep) = (chunks.mode(), ring.recent.value());
            chunks.trim_idle_retaining(MAX_POOLED_GENERATIONS, |generation| {
                ring_outlives_frame(generation.capacity, keep, mode)
            });
        }
    }
}
