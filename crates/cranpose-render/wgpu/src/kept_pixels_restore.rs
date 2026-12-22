// Packed GPU staging batches and off-frame preparation for kept-pixel restores.
//
// Each restore batch packs one or more validated `.pixels` entries into a
// single short-lived `MAP_WRITE | COPY_SRC` buffer mapped at creation, letting
// the frame encoder record one `copy_buffer_to_texture` per hit card with one
// staging allocation and zero frame-thread file I/O.

use std::{
    cmp::Reverse,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{Arc, Mutex},
};
#[cfg(not(target_os = "zkvm"))]
use std::{
    sync::{
        PoisonError,
        mpsc::{self, RecvTimeoutError},
    },
    thread::JoinHandle,
};

use cranpose_core::collections::map::HashMap;
#[cfg(not(target_os = "zkvm"))]
use web_time::Duration;

use crate::{
    frame_graph::align_u64_to,
    kept_pixels::{format_key, pixel_bytes, row_bytes},
    kept_pixels_file::{Head, Indexed},
};

// Maximum total packed bytes preloaded from `.pixels` during renderer startup.
// Keeps relaunch staging bounded even when the on-disk file approaches its
// 160-192 MiB retention ceiling.
const LAUNCH_PRELOAD_BUDGET: u64 = 4 << 20;

// Maximum total packed bytes prepared in one off-frame late-demand batch.
#[cfg(not(target_os = "zkvm"))]
const DEMAND_BATCH_BUDGET: u64 = 8 << 20;

// Strict DX12 texture placement alignment so strict devices never synthesize
// intermediate buffer copies in `wgpu_hal::dx12::command`.
const STRICT_OFFSET_ALIGNMENT: u64 = 512;

#[cfg(not(target_os = "zkvm"))]
const RESTORE_WORKER_IDLE_EXIT: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
pub(crate) struct PackPolicy {
    pub(crate) unrestricted_rows: bool,
    pub(crate) max_buffer_size: u64,
    #[cfg(not(target_os = "zkvm"))]
    pub(crate) direct_only_off_frame: bool,
}

impl PackPolicy {
    pub(crate) fn for_device(device: &wgpu::Device, _backend: wgpu::Backend) -> Self {
        Self {
            unrestricted_rows: device
                .features()
                .contains(wgpu::Features::UNRESTRICTED_BYTES_PER_ROW),
            max_buffer_size: device.limits().max_buffer_size,
            #[cfg(not(target_os = "zkvm"))]
            direct_only_off_frame: _backend == wgpu::Backend::Gl,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PackedEntry {
    pub(crate) head: Head,
    pub(crate) offset: u64,
    pub(crate) bytes_per_row: u32,
}

pub(crate) struct RestoreBatch {
    pub(crate) buffer: wgpu::Buffer,
    pub(crate) buffer_bytes: u64,
    pub(crate) entries: HashMap<u64, PackedEntry>,
    pub(crate) accounted: bool,
    pub(crate) from_demand: bool,
}

pub(crate) struct DirectEntry {
    pub(crate) head: Head,
    pub(crate) bytes: Vec<u8>,
    pub(crate) from_demand: bool,
}

pub(crate) struct PreparedRestore {
    pub(crate) generation: u64,
    pub(crate) batches: Vec<RestoreBatch>,
    pub(crate) direct: HashMap<u64, DirectEntry>,
    pub(crate) failed: Vec<u64>,
    pub(crate) requested_keys: Vec<u64>,
}

#[derive(Clone, Copy)]
struct CardPacking {
    key: u64,
    indexed: Indexed,
    unpadded: u32,
    bytes_per_row: u32,
    start_align: u64,
    packed_bytes: u64,
}

#[derive(Clone, Copy)]
struct PlannedCard {
    card: CardPacking,
    offset: u64,
}

pub(crate) fn head_matches_target(
    head: Head,
    size: (u32, u32),
    format: wgpu::TextureFormat,
) -> bool {
    head.width > 0
        && head.height > 0
        && head.format == format_key(format)
        && (head.width, head.height) == size
        && u64::from(head.len) == pixel_bytes(format, head.width, head.height)
}

fn card_packing(
    key: u64,
    indexed: Indexed,
    format: wgpu::TextureFormat,
    policy: PackPolicy,
) -> Option<CardPacking> {
    let head = indexed.head;
    if head.width == 0
        || head.height == 0
        || head.format != format_key(format)
        || u64::from(head.len) != pixel_bytes(format, head.width, head.height)
        || head.len == 0
    {
        return None;
    }
    let unpadded = row_bytes(format, head.width)?;
    let block_size = format.block_copy_size(Some(wgpu::TextureAspect::All))?;
    let (bytes_per_row, start_align) = if policy.unrestricted_rows {
        (
            unpadded.checked_next_multiple_of(block_size)?,
            u64::from(block_size.max(4)),
        )
    } else {
        (
            unpadded.checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)?,
            STRICT_OFFSET_ALIGNMENT.max(u64::from(block_size)),
        )
    };
    let packed_bytes = u64::from(bytes_per_row).checked_mul(u64::from(head.height))?;
    usize::try_from(packed_bytes).ok()?;
    Some(CardPacking {
        key,
        indexed,
        unpadded,
        bytes_per_row,
        start_align,
        packed_bytes,
    })
}

// Prepares the bounded launch working set directly from `earlier` during
// renderer construction so Frame 0 performs zero disk I/O.
pub(crate) fn prepare_launch_batches(
    file: &mut File,
    path: &Path,
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    policy: PackPolicy,
    launch: u32,
    index: &HashMap<u64, Indexed>,
) -> PreparedRestore {
    let mut candidates: Vec<CardPacking> = index
        .iter()
        .filter_map(|(&key, &indexed)| card_packing(key, indexed, format, policy))
        .collect();
    if candidates.is_empty() {
        return PreparedRestore {
            generation: 0,
            batches: Vec::new(),
            direct: HashMap::default(),
            failed: Vec::new(),
            requested_keys: Vec::new(),
        };
    }
    // Select the most recently used outputs within `LAUNCH_PRELOAD_BUDGET`.
    cranpose_ui_graphics::shared_sort::sort_by(&mut candidates, |a, b| {
        (
            launch.wrapping_sub(a.indexed.head.last),
            Reverse(a.indexed.offset),
        )
            .cmp(&(
                launch.wrapping_sub(b.indexed.head.last),
                Reverse(b.indexed.offset),
            ))
    });
    let mut selected = Vec::with_capacity(candidates.len());
    let mut total_bytes = 0u64;
    for card in candidates {
        let next = total_bytes.saturating_add(card.packed_bytes);
        if !selected.is_empty() && next > LAUNCH_PRELOAD_BUDGET {
            continue;
        }
        if selected.is_empty() && card.packed_bytes > LAUNCH_PRELOAD_BUDGET {
            continue;
        }
        total_bytes = next;
        selected.push(card);
    }
    pack_selected(file, path, Some(device), policy, 0, false, selected)
}

fn pack_selected(
    file: &mut File,
    path: &Path,
    device: Option<&wgpu::Device>,
    policy: PackPolicy,
    generation: u64,
    from_demand: bool,
    mut selected: Vec<CardPacking>,
) -> PreparedRestore {
    // Read sequentially in ascending file-offset order to avoid backwards seeks.
    cranpose_ui_graphics::shared_sort::sort_by(&mut selected, |a, b| {
        a.indexed.offset.cmp(&b.indexed.offset)
    });
    let mut batches = Vec::new();
    let mut direct = HashMap::default();
    let mut failed = Vec::new();
    let mut planned: Vec<PlannedCard> = Vec::new();
    let mut cursor = 0u64;
    let mut scratch: Vec<u8> = Vec::new();
    let mut flush = |planned: &mut Vec<PlannedCard>,
                     cursor: &mut u64,
                     file: &mut File,
                     failed: &mut Vec<u64>| {
        let buffer_bytes = align_u64_to(*cursor, wgpu::COPY_BUFFER_ALIGNMENT);
        let spec = BatchSpec {
            planned,
            buffer_bytes,
            from_demand,
        };
        let mut source = SourceFile { file, path };
        let mut sink = BatchSink {
            scratch: &mut scratch,
            failed,
        };
        flush_planned_batch(&mut source, device, &spec, &mut sink, &mut batches);
        planned.clear();
        *cursor = 0;
    };

    for card in selected {
        let use_direct = device.is_none()
            || align_u64_to(card.packed_bytes, wgpu::COPY_BUFFER_ALIGNMENT)
                > policy.max_buffer_size;
        if use_direct {
            read_direct_card(file, path, card, from_demand, &mut direct, &mut failed);
            continue;
        }
        let mut offset = align_u64_to(cursor, card.start_align);
        let Some(end) = offset.checked_add(card.packed_bytes) else {
            failed.push(card.key);
            continue;
        };
        let aligned_end = align_u64_to(end, wgpu::COPY_BUFFER_ALIGNMENT);
        if !planned.is_empty() && aligned_end > policy.max_buffer_size {
            flush(&mut planned, &mut cursor, file, &mut failed);
            offset = 0;
        }
        let Some(next_cursor) = offset.checked_add(card.packed_bytes) else {
            failed.push(card.key);
            continue;
        };
        planned.push(PlannedCard { card, offset });
        cursor = next_cursor;
    }

    flush(&mut planned, &mut cursor, file, &mut failed);

    PreparedRestore {
        generation,
        batches,
        direct,
        failed,
        requested_keys: Vec::new(),
    }
}

fn read_direct_card(
    file: &mut File,
    path: &Path,
    card: CardPacking,
    from_demand: bool,
    direct: &mut HashMap<u64, DirectEntry>,
    failed: &mut Vec<u64>,
) {
    let len = card.indexed.head.len as usize;
    let mut bytes = vec![0u8; len];
    match file
        .seek(SeekFrom::Start(card.indexed.offset))
        .and_then(|_| file.read_exact(&mut bytes))
    {
        Ok(()) => {
            direct.insert(
                card.key,
                DirectEntry {
                    head: card.indexed.head,
                    bytes,
                    from_demand,
                },
            );
        }
        Err(error) => {
            log::warn!("[kept-pixels] read {path:?}: {error}");
            failed.push(card.key);
        }
    }
}

struct SourceFile<'a> {
    file: &'a mut File,
    path: &'a Path,
}

struct BatchSpec<'a> {
    planned: &'a [PlannedCard],
    buffer_bytes: u64,
    from_demand: bool,
}

struct BatchSink<'a> {
    scratch: &'a mut Vec<u8>,
    failed: &'a mut Vec<u64>,
}

fn flush_planned_batch(
    source: &mut SourceFile<'_>,
    device: Option<&wgpu::Device>,
    spec: &BatchSpec<'_>,
    sink: &mut BatchSink<'_>,
    batches: &mut Vec<RestoreBatch>,
) {
    if let Some(dev) = device
        && let Some(batch) = materialize_batch(source, dev, spec, sink)
    {
        batches.push(batch);
    }
}

fn materialize_batch(
    source: &mut SourceFile<'_>,
    device: &wgpu::Device,
    spec: &BatchSpec<'_>,
    sink: &mut BatchSink<'_>,
) -> Option<RestoreBatch> {
    if spec.buffer_bytes == 0 || spec.planned.is_empty() {
        return None;
    }
    // `MAP_WRITE | COPY_SRC` with `mapped_at_creation: true` avoids a second
    // staging allocation inside wgpu even on discrete GPUs.
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Kept Pixels Restore"),
        size: spec.buffer_bytes,
        usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: true,
    });
    let mut entries = HashMap::default();
    entries.reserve(spec.planned.len());
    {
        let Ok(mut view) = buffer.slice(..).get_mapped_range_mut() else {
            buffer.unmap();
            sink.failed
                .extend(spec.planned.iter().map(|item| item.card.key));
            return None;
        };
        for item in spec.planned {
            let card = item.card;
            let len = card.indexed.head.len as usize;
            let Ok(start) = usize::try_from(item.offset) else {
                sink.failed.push(card.key);
                continue;
            };
            sink.scratch.resize(len, 0);
            match source
                .file
                .seek(SeekFrom::Start(card.indexed.offset))
                .and_then(|_| source.file.read_exact(sink.scratch))
            {
                Ok(()) => {
                    if card.bytes_per_row == card.unpadded {
                        view.slice(start..start + len).copy_from_slice(sink.scratch);
                    } else {
                        let src_row = card.unpadded as usize;
                        let dst_row = card.bytes_per_row as usize;
                        for (row_idx, src) in sink.scratch.chunks_exact(src_row).enumerate() {
                            let row_start = start + row_idx * dst_row;
                            view.slice(row_start..row_start + src_row)
                                .copy_from_slice(src);
                        }
                    }
                    entries.insert(
                        card.key,
                        PackedEntry {
                            head: card.indexed.head,
                            offset: item.offset,
                            bytes_per_row: card.bytes_per_row,
                        },
                    );
                }
                Err(error) => {
                    log::warn!("[kept-pixels] read {:?}: {error}", source.path);
                    sink.failed.push(card.key);
                }
            }
        }
    }
    buffer.unmap();
    if entries.is_empty() {
        return None;
    }
    Some(RestoreBatch {
        buffer,
        buffer_bytes: spec.buffer_bytes,
        entries,
        accounted: false,
        from_demand: spec.from_demand,
    })
}

#[cfg_attr(target_os = "zkvm", allow(dead_code))]
pub(crate) struct RestoreRequest {
    pub(crate) generation: u64,
    pub(crate) path: std::path::PathBuf,
    pub(crate) file: Arc<Mutex<File>>,
    pub(crate) device: wgpu::Device,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) policy: PackPolicy,
    pub(crate) entries: Vec<(u64, Indexed)>,
}

#[cfg(not(target_os = "zkvm"))]
pub(crate) struct RestoreWorker {
    requests: Option<mpsc::Sender<RestoreRequest>>,
    ready_tx: mpsc::Sender<PreparedRestore>,
    ready_rx: mpsc::Receiver<PreparedRestore>,
    thread: Option<JoinHandle<()>>,
}

#[cfg(not(target_os = "zkvm"))]
impl RestoreWorker {
    pub(crate) const fn supported() -> bool {
        true
    }

    pub(crate) fn spawn() -> Option<Self> {
        let (ready_tx, ready_rx) = mpsc::channel();
        let mut worker = Self {
            requests: None,
            ready_tx,
            ready_rx,
            thread: None,
        };
        worker.spawn_thread().then_some(worker)
    }

    fn spawn_thread(&mut self) -> bool {
        #[cfg(feature = "test-support")]
        if crate::pipeline_compiler::should_fail_spawn() {
            log::warn!("[kept-pixels] restore worker: simulated spawn failure");
            return false;
        }
        let (requests_tx, requests_rx) = mpsc::channel();
        let ready_tx = self.ready_tx.clone();
        let thread = std::thread::Builder::new()
            .name("kept-pixels-restore".into())
            .spawn(move || run_restore_worker(&requests_rx, &ready_tx));
        match thread {
            Ok(thread) => {
                self.requests = Some(requests_tx);
                self.thread = Some(thread);
                true
            }
            Err(error) => {
                log::warn!("[kept-pixels] restore worker: {error}");
                false
            }
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        self.thread.is_some()
    }

    pub(crate) fn reap_finished(&mut self) -> bool {
        if !self.thread.as_ref().is_some_and(JoinHandle::is_finished) {
            return false;
        }
        self.requests = None;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::warn!("[kept-pixels] restore worker panicked");
        }
        true
    }

    pub(crate) fn try_send(&mut self, request: RestoreRequest) -> Result<(), RestoreRequest> {
        if self.reap_finished() {
            return Err(request);
        }
        let Some(requests) = &self.requests else {
            return Err(request);
        };
        match requests.send(request) {
            Ok(()) => Ok(()),
            Err(mpsc::SendError(returned)) => {
                self.requests = None;
                if let Some(thread) = self.thread.take()
                    && thread.join().is_err()
                {
                    log::warn!("[kept-pixels] restore worker panicked");
                }
                Err(returned)
            }
        }
    }

    pub(crate) fn respawn_and_send(&mut self, request: RestoreRequest) -> bool {
        if !self.spawn_thread() {
            return false;
        }
        self.requests
            .as_ref()
            .is_some_and(|requests| requests.send(request).is_ok())
    }

    pub(crate) fn try_recv(&self) -> Option<PreparedRestore> {
        self.ready_rx.try_recv().ok()
    }
}

#[cfg(not(target_os = "zkvm"))]
impl Drop for RestoreWorker {
    fn drop(&mut self) {
        self.requests = None;
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::warn!("[kept-pixels] restore worker panicked");
        }
    }
}

#[cfg(feature = "test-support")]
static ABORT_RESTORE_WORKER: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(feature = "test-support")]
static ABORTED_RESTORE_REQUESTS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Forces the kept-pixel off-frame restore worker to exit without answering
/// incoming requests while held, exercising recovery from idle-timeout races
/// or worker panics through public renderer entry points.
#[cfg(feature = "test-support")]
pub struct KeptRestoreExitGuard {
    start_aborted: u64,
}

#[cfg(feature = "test-support")]
impl KeptRestoreExitGuard {
    /// Installs a process-wide override making the restore worker drop requests
    /// and exit unanswered until this guard is dropped.
    pub fn install() -> Self {
        let start_aborted = ABORTED_RESTORE_REQUESTS.load(std::sync::atomic::Ordering::Acquire);
        ABORT_RESTORE_WORKER.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Self { start_aborted }
    }

    /// How many restore requests were aborted while this guard has been held.
    pub fn aborted_requests(&self) -> u64 {
        ABORTED_RESTORE_REQUESTS
            .load(std::sync::atomic::Ordering::Acquire)
            .saturating_sub(self.start_aborted)
    }
}

#[cfg(feature = "test-support")]
impl Drop for KeptRestoreExitGuard {
    fn drop(&mut self) {
        ABORT_RESTORE_WORKER.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

#[cfg(all(not(target_os = "zkvm"), feature = "test-support"))]
fn should_abort_restore_request() -> bool {
    if ABORT_RESTORE_WORKER.load(std::sync::atomic::Ordering::Acquire) == 0 {
        return false;
    }
    ABORTED_RESTORE_REQUESTS.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    true
}

#[cfg(not(target_os = "zkvm"))]
fn run_restore_worker(
    requests: &mpsc::Receiver<RestoreRequest>,
    ready: &mpsc::Sender<PreparedRestore>,
) {
    loop {
        let request = match requests.recv_timeout(RESTORE_WORKER_IDLE_EXIT) {
            Ok(request) => request,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return,
        };
        #[cfg(feature = "test-support")]
        if should_abort_restore_request() {
            return;
        }
        let requested_keys: Vec<u64> = request.entries.iter().map(|&(key, _)| key).collect();
        let mut selected = Vec::with_capacity(request.entries.len());
        let mut unpackable = Vec::new();
        let mut total_bytes = 0u64;
        for (key, indexed) in request.entries {
            let Some(card) = card_packing(key, indexed, request.format, request.policy) else {
                unpackable.push(key);
                continue;
            };
            let next = total_bytes.saturating_add(card.packed_bytes);
            if !selected.is_empty() && next > DEMAND_BATCH_BUDGET {
                continue;
            }
            total_bytes = next;
            selected.push(card);
        }
        let mut file = request.file.lock().unwrap_or_else(PoisonError::into_inner);
        let target_device = (!request.policy.direct_only_off_frame).then_some(&request.device);
        let mut prepared = pack_selected(
            &mut file,
            &request.path,
            target_device,
            request.policy,
            request.generation,
            true,
            selected,
        );
        drop(file);
        prepared.requested_keys = requested_keys;
        prepared.failed.extend(unpackable);
        if ready.send(prepared).is_err() {
            return;
        }
    }
}

#[cfg(target_os = "zkvm")]
pub(crate) struct RestoreWorker;

#[cfg(target_os = "zkvm")]
impl RestoreWorker {
    pub(crate) const fn supported() -> bool {
        false
    }

    pub(crate) fn spawn() -> Option<Self> {
        None
    }

    pub(crate) const fn is_running(&self) -> bool {
        false
    }

    pub(crate) fn reap_finished(&mut self) -> bool {
        false
    }

    pub(crate) fn try_send(&mut self, request: RestoreRequest) -> Result<(), RestoreRequest> {
        Err(request)
    }

    pub(crate) fn respawn_and_send(&mut self, _request: RestoreRequest) -> bool {
        false
    }

    pub(crate) fn try_recv(&self) -> Option<PreparedRestore> {
        None
    }
}
