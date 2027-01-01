use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use web_time::{Duration, Instant};

use crate::{
    cache_folder::{FileStamp, FolderBusy, FolderLock},
    pipeline_compiler::JOBS_IN_FLIGHT,
    pipeline_disk_cache::{
        BUILD_KEY_LEN, PERSIST_LOCK, file_header_bytes, file_path, write_atomic_parts,
    },
    pipeline_recorder::PipelineRecorder,
    pipeline_records::{PipelineRecords, Recorded, ShaderPipelineRecord, last_learned},
};

const RECORDED_LAUNCHES: u8 = 4;
const MAX_RECORDS: usize = 256;
const PERSIST_QUIET: Duration = Duration::from_millis(500);
// Bounded checkpoint interval while background pipeline warm-up is running so
// compiles longer than `PERSIST_QUIET` do not dump the full cache after each job.
const PERSIST_WARMUP_CHECKPOINT: Duration = Duration::from_secs(4);
// How often the watcher asks for the folder that another process holds before
// it writes regardless. Android may have frozen that process.
const HELD_FOLDER_TRIES: u32 = 8;

fn merge_recorded_entries<T: Clone + PartialEq>(
    base: &[Recorded<T>],
    mut on_disk: Vec<Recorded<T>>,
) -> Vec<Recorded<T>> {
    for entry in base {
        if let Some(existing) = on_disk.iter_mut().find(|seen| seen.entry == entry.entry) {
            existing.age = existing.age.min(entry.age);
            existing.first_screen |= entry.first_screen;
        } else if on_disk.len() < MAX_RECORDS {
            on_disk.push(entry.clone());
        }
    }
    on_disk.truncate(MAX_RECORDS);
    on_disk
}

fn merge_records(base: &PipelineRecords, on_disk: PipelineRecords) -> PipelineRecords {
    let shaders = if base.from_other_build {
        on_disk.shaders
    } else {
        merge_recorded_entries(&base.shaders, on_disk.shaders)
    };
    PipelineRecords {
        shapes: merge_recorded_entries(&base.shapes, on_disk.shapes),
        shaders,
        fixed: merge_recorded_entries(&base.fixed, on_disk.fixed),
        draw_costs: last_learned(&on_disk.draw_costs, &base.draw_costs).to_vec(),
        from_other_build: false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompileActivity {
    Idle,
    Active,
}

impl CompileActivity {
    fn of(compiles: &AtomicUsize) -> Self {
        if compiles.load(Ordering::Acquire) > 0 {
            Self::Active
        } else {
            Self::Idle
        }
    }
}

#[derive(Clone, Copy)]
struct WaitWindows {
    quiet: Duration,
    checkpoint: Duration,
}

impl WaitWindows {
    fn for_activity(self, activity: CompileActivity, dirty_since: Instant) -> (Duration, Duration) {
        match activity {
            CompileActivity::Idle => (self.quiet, self.quiet),
            CompileActivity::Active => (
                self.checkpoint,
                self.checkpoint.saturating_sub(dirty_since.elapsed()),
            ),
        }
    }
}
// The persistence thread only serializes and writes cache files, so a 256 KiB
// stack replaces the OS 2 MiB default when it spawns on the first cache write.
const PERSIST_STACK_BYTES: usize = 256 * 1024;

fn file_matches_parts(path: &Path, parts: &[&[u8]]) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    let expected_len: u64 = parts.iter().map(|part| part.len() as u64).sum();
    if meta.len() != expected_len {
        return false;
    }
    let mut buf = [0u8; 8192];
    for part in parts {
        let mut offset = 0;
        while offset < part.len() {
            let want = (part.len() - offset).min(buf.len());
            let read = match file.read(&mut buf[..want]) {
                Ok(0) => return false,
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return false,
            };
            if part.get(offset..offset + read) != Some(&buf[..read]) {
                return false;
            }
            offset += read;
        }
    }
    true
}

fn write_file(job: &mut WatcherJob) {
    let started = Instant::now();
    let found = FileStamp::of(&job.path);
    if found != job.seen {
        if let Some(disk_records) =
            crate::pipeline_disk_cache::read_records(&job.path, job.build_key)
        {
            job.previous = Arc::new(merge_records(&job.previous, disk_records));
        }
        job.seen = found;
    }
    let cache = job.cache.as_ref();
    let path = &job.path;
    let previous = &job.previous;
    let recorder = &job.recorder;
    let draw_costs = last_learned(&recorder.drawn().draw_costs, &previous.draw_costs).to_vec();
    let blob = cache
        .and_then(|cache| {
            crate::pipeline_disk_cache::note_whole_read();
            cache.get_data()
        })
        .unwrap_or_default();
    // A launch closed before its first frame keeps the last launch's shapes
    // and fixed pipelines, while merging any runtime shaders whose background
    // warm-up finished (for example Android `MY_PACKAGE_REPLACED` preparation).
    let (header, key_count) = {
        let warmed = recorder.warmed_shaders().clone();
        let prev_fixed: Vec<_> = previous
            .fixed
            .iter()
            .map(|label| label.as_ref().map(String::as_str))
            .collect();
        if recorder.frame_drawn() {
            let drawn = recorder.drawn();
            let shapes = recent(&drawn.shapes, &previous.shapes);
            let session_shaders = session_with_warmed(&drawn.shaders, &warmed);
            let prev_shaders: Vec<_> = if previous.from_other_build {
                Vec::new()
            } else {
                previous.shaders.iter().map(Recorded::as_ref).collect()
            };
            let shaders = recent(&session_shaders, &prev_shaders);
            let fixed = recent(&drawn.fixed, &prev_fixed);
            let count = shapes.len() + shaders.len() + fixed.len();
            (
                file_header_bytes(job.build_key, &shapes, &shaders, &fixed, &draw_costs),
                count,
            )
        } else {
            let shaders = if previous.from_other_build {
                warmed_after_update(&previous.shaders, &warmed)
            } else {
                previous_with_warmed(&previous.shaders, &warmed)
            };
            let count = previous.shapes.len() + shaders.len() + prev_fixed.len();
            (
                file_header_bytes(
                    job.build_key,
                    &previous.shapes,
                    &shaders,
                    &prev_fixed,
                    &draw_costs,
                ),
                count,
            )
        }
    };
    let Some(header) = header else {
        return;
    };
    let parts = [header.as_slice(), blob.as_slice()];
    if file_matches_parts(path, &parts) {
        return;
    }
    match write_atomic_parts(path, &parts) {
        Ok(()) => {
            job.seen = FileStamp::of(path);
            log::info!(
                "[pipeline-cache] persisted {} B and {} recorded pipelines in {:.1} ms",
                blob.len(),
                key_count,
                crate::render::instant_ms(started, Instant::now()),
            );
        }
        Err(error) => log::warn!("[pipeline-cache] write {path:?}: {error}"),
    }
}

fn session_with_warmed<'a>(
    drawn: &'a [Recorded<ShaderPipelineRecord>],
    warmed: &'a [ShaderPipelineRecord],
) -> Vec<Recorded<&'a ShaderPipelineRecord>> {
    let mut combined: Vec<Recorded<&'a ShaderPipelineRecord>> =
        drawn.iter().map(Recorded::as_ref).collect();
    for entry in warmed {
        if !drawn.iter().any(|record| record.entry == *entry) {
            combined.push(Recorded {
                entry,
                age: 0,
                first_screen: false,
            });
        }
    }
    combined
}

fn previous_with_warmed<'a>(
    previous: &'a [Recorded<ShaderPipelineRecord>],
    warmed: &'a [ShaderPipelineRecord],
) -> Vec<Recorded<&'a ShaderPipelineRecord>> {
    let mut combined: Vec<Recorded<&'a ShaderPipelineRecord>> = previous
        .iter()
        .map(|record| {
            let age = if warmed.contains(&record.entry) {
                0
            } else {
                record.age
            };
            Recorded {
                entry: &record.entry,
                age,
                first_screen: record.first_screen,
            }
        })
        .collect();
    for entry in warmed {
        if combined.len() >= MAX_RECORDS {
            break;
        }
        if !previous.iter().any(|record| record.entry == *entry) {
            combined.push(Recorded {
                entry,
                age: 0,
                first_screen: false,
            });
        }
    }
    combined.truncate(MAX_RECORDS);
    combined
}

fn warmed_after_update<'a>(
    previous: &'a [Recorded<ShaderPipelineRecord>],
    warmed: &'a [ShaderPipelineRecord],
) -> Vec<Recorded<&'a ShaderPipelineRecord>> {
    warmed
        .iter()
        .take(MAX_RECORDS)
        .map(|entry| {
            let first_screen = previous
                .iter()
                .any(|record| record.entry == *entry && record.first_screen);
            Recorded {
                entry,
                age: 0,
                first_screen,
            }
        })
        .collect()
}

fn recent<T: Copy + PartialEq>(
    session: &[Recorded<T>],
    previous: &[Recorded<T>],
) -> Vec<Recorded<T>> {
    let mut out = Vec::with_capacity(session.len().min(MAX_RECORDS));
    out.extend(session.iter().copied().take(MAX_RECORDS));
    for &record in previous {
        if out.len() >= MAX_RECORDS {
            break;
        }
        if !session.iter().any(|drawn| drawn.entry == record.entry)
            && record.age + 1 < RECORDED_LAUNCHES
        {
            out.push(Recorded {
                age: record.age + 1,
                first_screen: false,
                ..record
            });
        }
    }
    out
}

static CHANGES: PersistSignal = PersistSignal::new(&JOBS_IN_FLIGHT);

pub(crate) fn note_change() {
    CHANGES.note_change();
}

pub(crate) fn note_compile_state_changed() {
    CHANGES.wake();
}

pub(crate) fn activate_dormant_with_scratch(scratch: &mut Vec<Weak<DormantWatcher>>) {
    CHANGES.activate_dormant_with_scratch(scratch);
}

// Activates any dirty dormant persistence watcher from an explicit off-frame
// call outside rendering and presentation when no compiler worker is running.
pub(crate) fn activate_dormant_off_frame() {
    let mut scratch = Vec::new();
    CHANGES.activate_dormant_with_scratch(&mut scratch);
}

struct DormantEntry {
    watcher: Weak<DormantWatcher>,
    dirty: bool,
}

struct SignalState {
    revision: u64,
    dormant: Vec<DormantEntry>,
}

static DIRTY_DORMANT: AtomicBool = AtomicBool::new(false);

#[inline]
pub(crate) fn has_dirty_dormant() -> bool {
    DIRTY_DORMANT.load(Ordering::Acquire)
}

fn sync_dirty_dormant(state: &mut SignalState) {
    state
        .dormant
        .retain(|entry| entry.watcher.strong_count() > 0);
    DIRTY_DORMANT.store(
        state.dormant.iter().any(|entry| entry.dirty),
        Ordering::Release,
    );
}

struct PersistSignal {
    state: Mutex<SignalState>,
    changed: Condvar,
    // The compiles that run now.
    compiles: &'static AtomicUsize,
}

#[derive(Debug, PartialEq, Eq)]
enum Wake {
    Quiet(u64),
    Stopped(u64),
}

impl PersistSignal {
    const fn new(compiles: &'static AtomicUsize) -> Self {
        Self {
            state: Mutex::new(SignalState {
                revision: 0,
                dormant: Vec::new(),
            }),
            changed: Condvar::new(),
            compiles,
        }
    }

    fn lock(&self) -> MutexGuard<'_, SignalState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn revision(&self) -> u64 {
        self.lock().revision
    }

    fn register_dormant(&self, mut job: WatcherJob) -> Arc<DormantWatcher> {
        let mut state = self.lock();
        job.written = state.revision;
        let watcher = Arc::new(DormantWatcher {
            stopped: Arc::clone(&job.stopped),
            state: Mutex::new(WatcherState::Dormant(job)),
            spawn_done: Condvar::new(),
        });
        state.dormant.push(DormantEntry {
            watcher: Arc::downgrade(&watcher),
            dirty: false,
        });
        sync_dirty_dormant(&mut state);
        drop(state);
        watcher
    }

    fn requeue_dormant(&self, watcher: &Arc<DormantWatcher>) {
        let entry = DormantEntry {
            watcher: Arc::downgrade(watcher),
            dirty: true,
        };
        let mut state = self.lock();
        state.dormant.push(entry);
        sync_dirty_dormant(&mut state);
        drop(state);
    }

    fn unregister_dormant(&self, watcher: &Arc<DormantWatcher>) {
        let target = Arc::downgrade(watcher);
        let mut state = self.lock();
        state
            .dormant
            .retain(|entry| !Weak::ptr_eq(&entry.watcher, &target));
        sync_dirty_dormant(&mut state);
        drop(state);
    }

    fn note_change(&self) {
        let has_dormant = {
            let mut state = self.lock();
            state.revision += 1;
            state
                .dormant
                .retain(|entry| entry.watcher.strong_count() > 0);
            for entry in &mut state.dormant {
                entry.dirty = true;
            }
            let dormant = !state.dormant.is_empty();
            DIRTY_DORMANT.store(dormant, Ordering::Release);
            drop(state);
            dormant
        };
        self.changed.notify_all();
        if has_dormant {
            self.dispatch_activation();
        }
    }

    fn dispatch_activation(&self) {
        let off_frame = crate::thread_state::with(|state| state.off_frame_builds.get());
        if !off_frame && !crate::pipeline_compiler::wake_worker_for_persist() {
            // Notify-only: never spawn `cranpose-pl-cache` during recording or
            // rendering. When no compiler worker is alive to activate it in
            // `service_off_frame`, flag the frame so `WgpuRenderer` activates
            // it off-frame after submit/present (or on the UI thread in
            // threaded mode), or drop flushes it synchronously.
            crate::thread_state::note_frame_needs_start();
        }
    }

    fn activate_dormant_with_scratch(&self, scratch: &mut Vec<Weak<DormantWatcher>>) {
        scratch.clear();
        {
            let mut state = self.lock();
            let mut idx = 0;
            while idx < state.dormant.len() {
                if state.dormant[idx].watcher.strong_count() == 0 {
                    state.dormant.swap_remove(idx);
                } else if state.dormant[idx].dirty {
                    scratch.push(state.dormant.swap_remove(idx).watcher);
                } else {
                    idx += 1;
                }
            }
            DIRTY_DORMANT.store(false, Ordering::Release);
            drop(state);
        }
        for weak in scratch.drain(..) {
            if let Some(watcher) = weak.upgrade()
                && !watcher.activate()
            {
                self.requeue_dormant(&watcher);
            }
        }
    }

    fn stop(&self, stopped: &AtomicBool) {
        stopped.store(true, Ordering::Release);
        self.wake();
    }

    // Holding the lock orders what the caller changed against a watcher between
    // its check and its wait, so the wake cannot be lost.
    fn wake(&self) {
        let _held = self.lock();
        self.changed.notify_all();
    }

    fn wait_for_quiet(&self, written: u64, windows: WaitWindows, stopped: &AtomicBool) -> Wake {
        let mut state = self
            .changed
            .wait_while(self.lock(), |state| {
                state.revision == written && !stopped.load(Ordering::Acquire)
            })
            .unwrap_or_else(PoisonError::into_inner);
        let dirty_since = Instant::now();
        loop {
            if stopped.load(Ordering::Acquire) {
                return Wake::Stopped(state.revision);
            }
            let seen = state.revision;
            let activity = CompileActivity::of(self.compiles);
            let (reported_wait, real_wait) = windows.for_activity(activity, dirty_since);
            let (next, timed_out) = self.wait_quiet_window(
                state,
                (seen, activity),
                (reported_wait, real_wait),
                stopped,
            );
            state = next;
            if timed_out {
                return Wake::Quiet(state.revision);
            }
        }
    }

    fn wait_quiet_window<'a>(
        &'a self,
        state: MutexGuard<'a, SignalState>,
        (seen, activity): (u64, CompileActivity),
        (reported_wait, real_wait): (Duration, Duration),
        stopped: &AtomicBool,
    ) -> (MutexGuard<'a, SignalState>, bool) {
        #[cfg(feature = "test-support")]
        if let Some(clock) = quiet_clock::active() {
            clock.begin_wait(seen, reported_wait);
            let next = self
                .changed
                .wait_while(state, |state| {
                    state.revision == seen
                        && !stopped.load(Ordering::Acquire)
                        && CompileActivity::of(self.compiles) == activity
                        && !clock.is_expired_or_released(seen)
                })
                .unwrap_or_else(PoisonError::into_inner);
            clock.end_wait();
            if stopped.load(Ordering::Acquire)
                || next.revision != seen
                || CompileActivity::of(self.compiles) != activity
            {
                return (next, false);
            }
            if clock.is_expired(seen) {
                return (next, true);
            }
            return self.wait_real_quiet_window(next, (seen, activity), real_wait, stopped);
        }
        #[cfg(not(feature = "test-support"))]
        let _ = reported_wait;
        self.wait_real_quiet_window(state, (seen, activity), real_wait, stopped)
    }

    fn wait_real_quiet_window<'a>(
        &'a self,
        state: MutexGuard<'a, SignalState>,
        (seen, activity): (u64, CompileActivity),
        wait: Duration,
        stopped: &AtomicBool,
    ) -> (MutexGuard<'a, SignalState>, bool) {
        if wait.is_zero() {
            return (state, true);
        }
        let (next, waited) = self
            .changed
            .wait_timeout_while(state, wait, |state| {
                state.revision == seen
                    && !stopped.load(Ordering::Acquire)
                    && CompileActivity::of(self.compiles) == activity
            })
            .unwrap_or_else(PoisonError::into_inner);
        (next, waited.timed_out())
    }
}

struct WatcherJob {
    cache: Option<wgpu::PipelineCache>,
    #[cfg(vulkan_spirv_cache)]
    spirv_cache: Option<Arc<crate::spirv_disk_cache::SpirvStageCache>>,
    path: PathBuf,
    previous: Arc<PipelineRecords>,
    recorder: PipelineRecorder,
    build_key: [u8; BUILD_KEY_LEN],
    written: u64,
    // The recorder's revision the file was last written or found at.
    records_written: Option<u64>,
    // `path` as `previous` was read from it or as this watcher left it.
    seen: Option<FileStamp>,
    stopped: Arc<AtomicBool>,
}

// What a write does while another process holds the folder of the files.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HeldFolder {
    LeaveIt,
    WriteAnyway,
}

impl WatcherJob {
    // Writes the cache files, unless the driver compiled nothing since its
    // data was read and the records and the stages are as the files keep them:
    // another renderer's builds of pipelines the device already holds change
    // none. Fails while another process holds the folder.
    fn persist(&mut self, held: HeldFolder) -> Result<(), FolderBusy> {
        #[cfg(vulkan_spirv_cache)]
        let stages = self
            .spirv_cache
            .as_deref()
            .filter(|spirv| spirv.has_new_stages());
        #[cfg(not(vulkan_spirv_cache))]
        let stages: Option<()> = None;
        let records = self.recorder.revision();
        let unsaved = self
            .cache
            .as_ref()
            .is_some_and(wgpu::PipelineCache::has_unsaved_data);
        let due = unsaved || self.records_written != Some(records);
        if !due && stages.is_none() {
            return Ok(());
        }
        let _guard = PERSIST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let folder = self.path.parent().unwrap_or_else(|| Path::new("."));
        let _folder = match (FolderLock::try_acquire(folder), held) {
            (Err(busy), HeldFolder::LeaveIt) => return Err(busy),
            (folder, _) => folder.ok(),
        };
        #[cfg(vulkan_spirv_cache)]
        if let Some(spirv) = stages {
            spirv.persist();
        }
        if due {
            write_file(self);
            self.records_written = Some(records);
        }
        Ok(())
    }

    fn persist_at_exit(&mut self) {
        let written = self.persist(HeldFolder::WriteAnyway);
        debug_assert!(written.is_ok(), "an exit writes though the folder is held");
    }
}

enum WatcherState {
    Dormant(WatcherJob),
    Spawning,
    Active(std::thread::JoinHandle<()>),
    Done,
}

pub(crate) struct DormantWatcher {
    stopped: Arc<AtomicBool>,
    state: Mutex<WatcherState>,
    spawn_done: Condvar,
}

impl DormantWatcher {
    // Spawns the persistence thread outside `self.state`. Returns `false` when
    // thread creation fails so the caller can retry off-frame or flush on drop.
    fn activate(&self) -> bool {
        if self.stopped.load(Ordering::Acquire) {
            return true;
        }
        let job = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if self.stopped.load(Ordering::Acquire) {
                return true;
            }
            let WatcherState::Dormant(job) = std::mem::replace(&mut *state, WatcherState::Spawning)
            else {
                return true;
            };
            drop(state);
            job
        };
        let slot = Arc::new(Mutex::new(Some(job)));
        let thread_slot = Arc::clone(&slot);
        let spawned = crate::pipeline_compiler::spawn_named_thread_with_stack(
            "cranpose-pl-cache",
            Some(PERSIST_STACK_BYTES),
            move || {
                crate::fast_cores::use_every_core();
                crate::fast_cores::FramePriority::Behind.apply_to_current_thread();
                if let Some(job) = thread_slot
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                {
                    run_watcher(job);
                }
            },
        );
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let ok = match spawned {
            Ok(thread) => {
                *state = WatcherState::Active(thread);
                true
            }
            Err(error) => {
                log::warn!("[pipeline-cache] persist thread failed to spawn: {error}");
                *state = match slot.lock().unwrap_or_else(PoisonError::into_inner).take() {
                    Some(job) => WatcherState::Dormant(job),
                    None => WatcherState::Done,
                };
                false
            }
        };
        drop(state);
        self.spawn_done.notify_all();
        ok
    }
}

fn run_watcher(mut job: WatcherJob) {
    let windows = WaitWindows {
        quiet: PERSIST_QUIET,
        checkpoint: PERSIST_WARMUP_CHECKPOINT,
    };
    let mut tries: u32 = 0;
    loop {
        match CHANGES.wait_for_quiet(job.written, windows, &job.stopped) {
            Wake::Quiet(revision) => {
                tries += 1;
                let held = if tries < HELD_FOLDER_TRIES {
                    HeldFolder::LeaveIt
                } else {
                    HeldFolder::WriteAnyway
                };
                let persisted = job.persist(held);
                if persisted.is_ok() {
                    tries = 0;
                    job.written = revision;
                }
                #[cfg(feature = "test-support")]
                if let Some(clock) = quiet_clock::active() {
                    match persisted {
                        Ok(()) => clock.note_persisted(revision),
                        Err(FolderBusy) => clock.note_refused(revision),
                    }
                }
            }
            Wake::Stopped(revision) => {
                if revision != job.written {
                    job.persist_at_exit();
                }
                return;
            }
        }
    }
}

// Keeps the cache's watcher ready to write new pipelines to disk without
// spawning a thread at launch when no pipeline changes occur.
pub(crate) struct PersistWatcher {
    dormant: Arc<DormantWatcher>,
}

impl Drop for PersistWatcher {
    fn drop(&mut self) {
        self.dormant.stopped.store(true, Ordering::Release);
        let state = {
            let mut guard = self
                .dormant
                .spawn_done
                .wait_while(
                    self.dormant
                        .state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner),
                    |state| matches!(state, WatcherState::Spawning),
                )
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *guard, WatcherState::Done)
        };
        CHANGES.unregister_dormant(&self.dormant);
        CHANGES.stop(&self.dormant.stopped);
        match state {
            WatcherState::Active(thread) => {
                if thread.join().is_err() {
                    log::warn!("[pipeline-cache] persist thread panicked during shutdown");
                }
            }
            WatcherState::Dormant(mut job) => {
                if CHANGES.revision() != job.written {
                    job.persist_at_exit();
                }
            }
            WatcherState::Spawning | WatcherState::Done => {}
        }
    }
}

pub(crate) fn spawn_persist_watcher(
    cache: Option<wgpu::PipelineCache>,
    #[cfg(vulkan_spirv_cache)] spirv_cache: Option<Arc<crate::spirv_disk_cache::SpirvStageCache>>,
    (previous, seen): (Arc<PipelineRecords>, Option<FileStamp>),
    recorder: PipelineRecorder,
    build_key: [u8; BUILD_KEY_LEN],
) -> Option<PersistWatcher> {
    let path = file_path()?;
    let dormant = CHANGES.register_dormant(WatcherJob {
        cache,
        #[cfg(vulkan_spirv_cache)]
        spirv_cache,
        path,
        previous,
        recorder,
        build_key,
        written: 0,
        records_written: None,
        seen,
        stopped: Arc::new(AtomicBool::new(false)),
    });
    Some(PersistWatcher { dormant })
}

#[cfg(feature = "test-support")]
mod quiet_clock;

#[cfg(feature = "test-support")]
pub use quiet_clock::QuietClock;

#[cfg(test)]
#[path = "tests/pipeline_persist_tests.rs"]
mod tests;
