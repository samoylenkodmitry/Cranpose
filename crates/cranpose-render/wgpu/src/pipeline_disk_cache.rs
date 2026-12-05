use std::{
    hash::Hasher,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use cranpose_ui_graphics::FxHasher;
use web_time::{Duration, Instant};

use crate::{
    pipeline_recorder::PipelineRecorder,
    pipeline_records::{self, PipelineRecords, Recorded, ShaderPipelineRecord},
};

fn disk_cache_enabled() -> bool {
    !cranpose_core::DIAGNOSTICS.pipeline_disk_cache.equals("0")
}

static HOST_FILE: OnceLock<PathBuf> = OnceLock::new();

/// Names the file the driver's compiled pipelines are kept in between runs.
///
/// This crate renders and does not know where an application may write, so the
/// platform backend passes the path in once, before the first device is
/// created. Without it the cache lives and dies with the process, and every
/// launch pays the driver's compile again. A later call is ignored: the
/// loaded blob and the watcher that writes it back must name one file.
pub fn set_file_path(path: PathBuf) {
    let _ = HOST_FILE.set(path);
}

pub(crate) fn file_path() -> Option<PathBuf> {
    if !disk_cache_enabled() {
        return None;
    }
    match cranpose_core::debug_toggles::debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE") {
        Some(path) if !path.is_empty() => Some(PathBuf::from(path)),
        _ => HOST_FILE.get().cloned(),
    }
}

/// What the last launches left for this one: the driver's compiled
/// pipelines, where the device keeps them, and the pipelines those launches
/// drew with.
pub(crate) struct Loaded {
    pub(crate) cache: Option<wgpu::PipelineCache>,
    pub(crate) records: Arc<PipelineRecords>,
    /// Whether another build wrote the records: an update, whose compiled
    /// pipelines are gone.
    pub(crate) updated: bool,
    pub(crate) first_screen: FirstScreenPipelines,
}

// Whether a launch finds its first screen's pipelines compiled.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirstScreenPipelines {
    // The driver cache was filled from this build's compiled pipelines, so a
    // recorded pipeline builds from it as a cache hit.
    Cached,
    // A launch of this build recorded its first screen, and the system keeps
    // what it compiled: Metal offers no cache of the app's own.
    Compiled,
    // A fresh install, cleared data or an update: everything compiles, the
    // stand-ins first, as a driver compiling the rest beside them holds the
    // first frame.
    Cold,
}

pub(crate) fn load(device: &wgpu::Device) -> Loaded {
    let path = file_path();
    let file = path.as_deref().and_then(|path| match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            log::warn!("[pipeline-cache] unreadable {path:?}: {error}");
            None
        }
    });
    let contents = file.as_deref().and_then(current_contents);
    let updated = contents
        .as_ref()
        .is_some_and(|contents| !contents.this_build);
    let data = contents
        .as_ref()
        .and_then(|contents| contents.blob)
        .filter(|blob| !blob.is_empty());
    let cache = driver_cache(device, data, file.as_deref(), updated);
    let first_screen = if data.is_some() && cache.is_some() {
        FirstScreenPipelines::Cached
    } else if contents
        .as_ref()
        .is_some_and(|contents| contents.this_build && !contents.first_screen.0.is_empty())
    {
        FirstScreenPipelines::Compiled
    } else {
        FirstScreenPipelines::Cold
    };
    Loaded {
        first_screen,
        cache,
        records: Arc::new(contents.map_or_default(Contents::into_records)),
        updated,
    }
}

/// Starts the cache file at `path` from `seed`, a cache file an app ships
/// for its fresh installs, unless the file exists. A seed another GPU or
/// driver wrote counts as another build's: its records name what the app
/// draws, but its compiled pipelines are that driver's, so it is written
/// under a build key no build has and loads without them.
pub fn seed(path: &Path, mut bytes: Vec<u8>, same_driver: bool) {
    let _guard = PERSIST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    if path.exists() {
        return;
    }
    if !same_driver && let Some(build) = bytes.get_mut(..blob_key().len()) {
        build.fill(0);
    }
    match write_atomic(path, &bytes) {
        Ok(()) => log::info!(
            "[pipeline-cache] seeded {} B from the app{}",
            bytes.len(),
            if same_driver { "" } else { ", records only" },
        ),
        Err(error) => log::warn!("[pipeline-cache] seeding {path:?}: {error}"),
    }
}

/// The device's pipeline cache, filled from `data` when the file had this
/// build's.
fn driver_cache(
    device: &wgpu::Device,
    data: Option<&[u8]>,
    file: Option<&[u8]>,
    updated: bool,
) -> Option<wgpu::PipelineCache> {
    if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
        log::info!(
            "[pipeline-cache] not offered by {:?}; compiled pipelines persist only as far \
             as the driver's own cache does",
            device.adapter_info().backend
        );
        return None;
    }
    // SAFETY: `data` is this build's own `get_data` output, and `fallback:
    // true` has wgpu validate the header and fall back to an empty cache.
    #[expect(unsafe_code, reason = "wgpu takes the pipeline cache bytes on trust")]
    let cache = unsafe {
        device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("cranpose pipeline disk cache"),
            data,
            fallback: true,
        })
    };
    match (data, file) {
        (Some(data), _) => log::info!("[pipeline-cache] loaded {} B from disk", data.len()),
        (None, Some(file)) if updated => log::info!(
            "[pipeline-cache] cold: dropped {} B compiled from other shaders",
            file.len()
        ),
        (None, _) => log::info!("[pipeline-cache] cold (no blob on disk)"),
    }
    Some(cache)
}

const FILE_LAYOUT: u32 = 4;

/// Names what fills a file: its layout, the framework's WGSL sources, and
/// this crate's version, which changes with each release of the shader
/// rewrites, pipeline layouts and translator between those sources and the
/// driver, and with every pipeline key's layout.
///
/// The driver keeps every pipeline of the blob it loads in the cache it saves,
/// so a blob kept across shader changes only grows, and the driver holds all
/// of it resident. A file under another key loads cold and is replaced.
fn blob_key() -> [u8; 8] {
    let mut hasher = FxHasher::default();
    hasher.write_u32(FILE_LAYOUT);
    hasher.write_u64(cranpose_ui_graphics::framework_shaders::SOURCES_KEY);
    hasher.write(env!("CARGO_PKG_VERSION").as_bytes());
    hasher.finish().to_le_bytes()
}

struct Contents<'a> {
    first_screen: FirstScreenKeys<'a>,
    records: PipelineRecords,
    /// Whether this build wrote the file.
    this_build: bool,
    blob: Option<&'a [u8]>,
}

impl Contents<'_> {
    /// The records, the last first screen's shapes among them.
    fn into_records(self) -> PipelineRecords {
        let mut records = self.records;
        records.from_other_build = !self.this_build;
        records.shapes.splice(
            0..0,
            self.first_screen.map(|key| Recorded {
                entry: key,
                age: 0,
                first_screen: true,
            }),
        );
        records
    }
}

#[derive(Clone)]
struct FirstScreenKeys<'a>(&'a [u8]);

impl Iterator for FirstScreenKeys<'_> {
    type Item = u64;

    fn next(&mut self) -> Option<u64> {
        let (key, rest) = self.0.split_first_chunk::<8>()?;
        self.0 = rest;
        Some(u64::from_le_bytes(*key))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len(), Some(self.len()))
    }
}

impl ExactSizeIterator for FirstScreenKeys<'_> {
    fn len(&self) -> usize {
        self.0.len() / 8
    }
}

fn current_contents(file: &[u8]) -> Option<Contents<'_>> {
    let (build, rest) = file.split_first_chunk::<8>()?;
    let rest = rest.strip_prefix(crate::render::ShapePipelineKey::DISK_LAYOUT.as_slice())?;
    let (count, rest) = rest.split_first_chunk::<4>()?;
    let keys_len = usize::try_from(u32::from_le_bytes(*count))
        .ok()?
        .checked_mul(8)?;
    let (keys, rest) = rest.split_at_checked(keys_len)?;
    // The shape keys stand on their own: records that do not decode cost
    // only themselves and the driver blob behind them.
    let (records, blob) = pipeline_records::decode(rest).map_or_else(
        || (PipelineRecords::default(), None),
        |(records, blob)| (records, Some(blob)),
    );
    let this_build = *build == blob_key();
    Some(Contents {
        first_screen: FirstScreenKeys(keys),
        records,
        this_build,
        blob: blob.filter(|_| this_build),
    })
}

/// The file holding `shapes`, the first screen's ahead of the records, the
/// other records, and `blob`.
fn file_bytes<'a>(
    shapes: impl Iterator<Item = Recorded<u64>> + Clone,
    shaders: impl Iterator<Item = Recorded<&'a ShaderPipelineRecord>>,
    fixed: impl Iterator<Item = Recorded<&'a str>>,
    blob: &[u8],
) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(4096 + blob.len());
    bytes.extend_from_slice(&blob_key());
    bytes.extend_from_slice(&crate::render::ShapePipelineKey::DISK_LAYOUT);
    let first_screen = shapes.clone().filter(|shape| shape.first_screen);
    bytes.extend_from_slice(
        &u32::try_from(first_screen.clone().count())
            .ok()?
            .to_le_bytes(),
    );
    for shape in first_screen {
        bytes.extend_from_slice(&shape.entry.to_le_bytes());
    }
    pipeline_records::encode(
        shapes.filter(|shape| !shape.first_screen),
        shaders,
        fixed,
        &mut bytes,
    )?;
    bytes.extend_from_slice(blob);
    Some(bytes)
}

static PERSIST_LOCK: Mutex<()> = Mutex::new(());

fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = crate::kept_pixels_file::unique_temp_path(path);
    if let Err(error) = write_file(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path)) {
        drop(std::fs::remove_file(&tmp));
        return Err(error);
    }
    Ok(())
}

pub(crate) fn persist(
    cache: Option<&wgpu::PipelineCache>,
    path: &Path,
    previous: &PipelineRecords,
    recorder: &PipelineRecorder,
) {
    let started = Instant::now();
    let _guard = PERSIST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let blob = cache
        .and_then(wgpu::PipelineCache::get_data)
        .unwrap_or_default();
    let existing = std::fs::read(path).ok();
    // A launch closed before its first frame keeps the last launch's shapes
    // and fixed pipelines, while merging any runtime shaders whose background
    // warm-up finished (for example Android `MY_PACKAGE_REPLACED` preparation).
    let (bytes, key_count) = {
        let warmed = recorder.warmed_shaders().clone();
        if recorder.frame_drawn() {
            let drawn = recorder.drawn();
            let shapes = recent(
                drawn.shapes.iter().copied(),
                previous.shapes.iter().copied(),
            );
            let session_shaders = session_with_warmed(&drawn.shaders, &warmed);
            let carried_previous =
                (!previous.from_other_build).then_some(previous.shaders.as_slice());
            let shaders = recent(
                session_shaders.iter().copied(),
                carried_previous.into_iter().flatten().map(Recorded::as_ref),
            );
            let fixed = recent(
                drawn.fixed.iter().copied(),
                previous
                    .fixed
                    .iter()
                    .map(|label| label.as_ref().map(String::as_str)),
            );
            let count = shapes.clone().count() + shaders.clone().count() + fixed.clone().count();
            (file_bytes(shapes, shaders, fixed, &blob), count)
        } else {
            let shaders = if previous.from_other_build {
                warmed_after_update(&previous.shaders, &warmed)
            } else {
                previous_with_warmed(&previous.shaders, &warmed)
            };
            let count = previous.shapes.len() + shaders.len() + previous.fixed.len();
            (
                file_bytes(
                    previous.shapes.iter().copied(),
                    shaders.into_iter(),
                    previous
                        .fixed
                        .iter()
                        .map(|label| label.as_ref().map(String::as_str)),
                    &blob,
                ),
                count,
            )
        }
    };
    let Some(bytes) = bytes else {
        return;
    };
    if existing.is_some_and(|existing| existing == bytes) {
        return;
    }
    match write_atomic(path, &bytes) {
        Ok(()) => log::info!(
            "[pipeline-cache] persisted {} B and {} recorded pipelines in {:.1} ms",
            blob.len(),
            key_count,
            crate::render::instant_ms(started, Instant::now()),
        ),
        Err(error) => log::warn!("[pipeline-cache] write {path:?}: {error}"),
    }
}

/// How many launches a pipeline stays recorded after the last that drew
/// with it.
const RECORDED_LAUNCHES: u8 = 4;
/// The most pipelines of each kind the file records.
const MAX_RECORDS: usize = 256;

// Drawn shaders for this launch followed by warmed shaders that did not draw
// yet, without duplicating entries already drawn.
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

// Previous launch's recorded shaders preserved verbatim (refreshing age for
// re-warmed entries) plus any newly warmed shaders from a no-frame session.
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

// After an update discarded the prior build's driver blob, emit only shaders
// compiled into this build's cache (preserving `first_screen` flags from
// `previous`) so uncompiled old shaders are never trusted as cache hits.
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

/// This launch's pipelines, then those of the previous launches it did not
/// draw with, a launch older: each while it is younger than
/// [`RECORDED_LAUNCHES`], at most [`MAX_RECORDS`] of them.
fn recent<T: Copy + PartialEq>(
    session: impl Iterator<Item = Recorded<T>> + Clone,
    previous: impl Iterator<Item = Recorded<T>> + Clone,
) -> impl Iterator<Item = Recorded<T>> + Clone {
    let drawn = session.clone();
    session
        .chain(previous.filter_map(move |record| {
            let unseen = !drawn.clone().any(|drawn| drawn.entry == record.entry);
            (unseen && record.age + 1 < RECORDED_LAUNCHES).then_some(Recorded {
                age: record.age + 1,
                first_screen: false,
                ..record
            })
        }))
        .take(MAX_RECORDS)
}

/// How long pipeline builds must pause before the cache is written. A burst
/// of builds, such as a screen's first frames, is written once after its last
/// build, and a session closed a moment after launch still keeps what the
/// launch compiled, so the next launch skips those compiles.
const PERSIST_QUIET: Duration = Duration::from_millis(500);

static CHANGES: PersistSignal = PersistSignal::new();

/// Counts a change the cache file should keep, such as a pipeline build,
/// and wakes the watchers waiting to write it.
pub(crate) fn note_change() {
    CHANGES.note_change();
}

struct PersistSignal {
    revision: Mutex<u64>,
    changed: Condvar,
}

/// Why a watcher woke, with the build count at that moment.
enum Wake {
    /// Builds past the written count paused for the quiet period.
    Quiet(u64),
    /// The watcher's owner let it go.
    Stopped(u64),
}

impl PersistSignal {
    const fn new() -> Self {
        Self {
            revision: Mutex::new(0),
            changed: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, u64> {
        self.revision.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note_change(&self) {
        *self.lock() += 1;
        self.changed.notify_all();
    }

    fn stop(&self, stopped: &AtomicBool) {
        stopped.store(true, Ordering::Release);
        // Holding the lock orders the flag against a watcher between its
        // check and its wait, so the wake below cannot be lost.
        let _held = self.lock();
        self.changed.notify_all();
    }

    fn wait_for_quiet(&self, written: u64, quiet: Duration, stopped: &AtomicBool) -> Wake {
        let mut revision = self
            .changed
            .wait_while(self.lock(), |revision| {
                *revision == written && !stopped.load(Ordering::Acquire)
            })
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if stopped.load(Ordering::Acquire) {
                return Wake::Stopped(*revision);
            }
            let seen = *revision;
            let (next, timed_out) = self.wait_quiet_window(revision, seen, quiet, stopped);
            revision = next;
            if timed_out {
                return Wake::Quiet(*revision);
            }
        }
    }

    fn wait_quiet_window<'a>(
        &'a self,
        revision: MutexGuard<'a, u64>,
        seen: u64,
        quiet: Duration,
        stopped: &AtomicBool,
    ) -> (MutexGuard<'a, u64>, bool) {
        #[cfg(feature = "test-support")]
        if let Some(clock) = quiet_clock::active() {
            clock.begin_wait(seen, quiet);
            let next = self
                .changed
                .wait_while(revision, |revision| {
                    *revision == seen
                        && !stopped.load(Ordering::Acquire)
                        && !clock.is_expired_or_released(seen)
                })
                .unwrap_or_else(PoisonError::into_inner);
            clock.end_wait();
            if stopped.load(Ordering::Acquire) || *next != seen {
                return (next, false);
            }
            if clock.is_expired(seen) {
                return (next, true);
            }
            return self.wait_real_quiet_window(next, seen, quiet, stopped);
        }
        self.wait_real_quiet_window(revision, seen, quiet, stopped)
    }

    fn wait_real_quiet_window<'a>(
        &'a self,
        revision: MutexGuard<'a, u64>,
        seen: u64,
        quiet: Duration,
        stopped: &AtomicBool,
    ) -> (MutexGuard<'a, u64>, bool) {
        let (next, waited) = self
            .changed
            .wait_timeout_while(revision, quiet, |revision| {
                *revision == seen && !stopped.load(Ordering::Acquire)
            })
            .unwrap_or_else(PoisonError::into_inner);
        (next, waited.timed_out())
    }
}

/// Keeps the cache's watcher writing new pipelines to disk. Dropping it
/// writes what is still unwritten and ends the watcher.
pub(crate) struct PersistWatcher {
    stopped: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for PersistWatcher {
    fn drop(&mut self) {
        CHANGES.stop(&self.stopped);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::warn!("[pipeline-cache] persist thread panicked during shutdown");
        }
    }
}

pub(crate) fn spawn_persist_watcher(
    cache: Option<wgpu::PipelineCache>,
    previous: Arc<PipelineRecords>,
    recorder: PipelineRecorder,
) -> Option<PersistWatcher> {
    let path = file_path()?;
    let stopped = Arc::new(AtomicBool::new(false));
    let watcher_stopped = Arc::clone(&stopped);
    let mut written = *CHANGES.lock();
    let spawned = std::thread::Builder::new()
        .name("cranpose-pl-cache".into())
        .spawn(move || {
            loop {
                match CHANGES.wait_for_quiet(written, PERSIST_QUIET, &watcher_stopped) {
                    Wake::Quiet(revision) => {
                        persist(cache.as_ref(), &path, &previous, &recorder);
                        written = revision;
                        #[cfg(feature = "test-support")]
                        if let Some(clock) = quiet_clock::active() {
                            clock.note_persisted(revision);
                        }
                    }
                    Wake::Stopped(revision) => {
                        if revision != written {
                            persist(cache.as_ref(), &path, &previous, &recorder);
                        }
                        return;
                    }
                }
            }
        });
    match spawned {
        Ok(thread) => Some(PersistWatcher {
            stopped,
            thread: Some(thread),
        }),
        Err(error) => {
            log::warn!("[pipeline-cache] persist thread failed to spawn: {error}");
            None
        }
    }
}

#[cfg(feature = "test-support")]
mod quiet_clock {
    use std::sync::{Arc, Condvar, Mutex, PoisonError};

    use web_time::Duration;

    use super::CHANGES;

    #[derive(Default)]
    struct State {
        waiting: Option<(u64, Duration)>,
        checks: u64,
        expired_through: u64,
        persisted_through: u64,
        persisted_count: u64,
        released: bool,
    }

    pub(super) struct Inner {
        state: Mutex<State>,
        changed: Condvar,
    }

    static ACTIVE: Mutex<Option<Arc<Inner>>> = Mutex::new(None);

    pub(super) fn active() -> Option<Arc<Inner>> {
        ACTIVE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(Arc::clone)
    }

    impl Inner {
        pub(super) fn begin_wait(&self, seen: u64, quiet: Duration) {
            {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.waiting = Some((seen, quiet));
            }
            self.changed.notify_all();
        }

        pub(super) fn end_wait(&self) {
            {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.waiting = None;
            }
            self.changed.notify_all();
        }

        pub(super) fn is_expired(&self, seen: u64) -> bool {
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .expired_through
                >= seen
        }

        pub(super) fn is_expired_or_released(&self, seen: u64) -> bool {
            let done = {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.checks += 1;
                state.released || state.expired_through >= seen
            };
            self.changed.notify_all();
            done
        }

        pub(super) fn note_persisted(&self, revision: u64) {
            {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.persisted_through = state.persisted_through.max(revision);
                state.persisted_count += 1;
            }
            self.changed.notify_all();
        }
    }

    /// Drives the pipeline disk cache watcher's quiet-period deadlines
    /// deterministically in integration tests.
    pub struct QuietClock {
        inner: Arc<Inner>,
    }

    impl QuietClock {
        /// Installs a controlled quiet-period clock until dropped.
        pub fn install() -> Self {
            let inner = Arc::new(Inner {
                state: Mutex::new(State::default()),
                changed: Condvar::new(),
            });
            *ACTIVE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&inner));
            Self { inner }
        }

        /// Waits until the watcher is parked in a quiet wait covering every
        /// change already noted, returning `(revision, requested_quiet)`.
        pub fn wait_until_settled_quiet_wait(&self) -> (u64, Duration) {
            let target = *CHANGES.lock();
            let waiting = self
                .inner
                .changed
                .wait_while(
                    self.inner
                        .state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner),
                    |state| !matches!(state.waiting, Some((rev, _)) if rev >= target),
                )
                .unwrap_or_else(PoisonError::into_inner)
                .waiting;
            waiting.expect("quiet wait revision")
        }

        /// Expires quiet deadlines up through `revision` and waits for the
        /// watcher to observe the notification.
        pub fn expire(&self, revision: u64) {
            let before_checks = {
                let mut state = self
                    .inner
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                state.expired_through = state.expired_through.max(revision);
                state.checks
            };
            {
                let _held = CHANGES.lock();
                CHANGES.changed.notify_all();
            }
            let _state = self
                .inner
                .changed
                .wait_while(
                    self.inner
                        .state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner),
                    |state| state.checks == before_checks && state.persisted_through < revision,
                )
                .unwrap_or_else(PoisonError::into_inner);
        }

        /// Waits until the watcher finishes persisting at least `revision`.
        pub fn wait_until_persisted(&self, revision: u64) {
            let _state = self
                .inner
                .changed
                .wait_while(
                    self.inner
                        .state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner),
                    |state| state.persisted_through < revision,
                )
                .unwrap_or_else(PoisonError::into_inner);
        }

        /// How many quiet-period writes completed since this clock was installed.
        pub fn persisted_count(&self) -> u64 {
            self.inner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .persisted_count
        }
    }

    impl Drop for QuietClock {
        fn drop(&mut self) {
            {
                let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
                if active
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &self.inner))
                {
                    *active = None;
                }
            }
            {
                let mut state = self
                    .inner
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                state.released = true;
            }
            self.inner.changed.notify_all();
            let _held = CHANGES.lock();
            CHANGES.changed.notify_all();
        }
    }
}

#[cfg(feature = "test-support")]
pub use quiet_clock::QuietClock;

#[cfg(feature = "test-support")]
pub use crate::precompiled_shaders::{
    clear_prebuilt_metal_archives, clear_registered_precompiled_shader_variants,
    prebuilt_metal_archive_stats,
};
pub use crate::precompiled_shaders::{
    register_prebuilt_metal_archive, register_precompiled_shader_variant,
    register_precompiled_shader_variants,
};

pub(crate) fn create_passthrough_shader_module(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    precompiled: &cranpose_ui_graphics::PrecompiledShader,
) -> Option<wgpu::ShaderModule> {
    use std::borrow::Cow;

    if !device
        .features()
        .contains(wgpu::Features::PASSTHROUGH_SHADERS)
    {
        return None;
    }
    let started = Instant::now();
    let desc = match backend {
        wgpu::Backend::Metal => {
            let bytes = precompiled.metallib.as_deref().filter(|b| !b.is_empty())?;
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            let label = if precompiled.metal_binary_archive {
                wgpu::hal::metal::PREBUILT_ARCHIVE_SHADER_LABEL
            } else {
                "RuntimeShader Precompiled MetalLib"
            };
            #[cfg(not(any(target_os = "macos", target_os = "ios")))]
            let label = "RuntimeShader Precompiled MetalLib";
            wgpu::ShaderModuleDescriptorPassthrough {
                label: Some(label),
                metallib: Some(Cow::Borrowed(bytes)),
                ..Default::default()
            }
        }
        wgpu::Backend::Vulkan => {
            let bytes = precompiled
                .spirv
                .as_deref()
                .filter(|b| b.len() >= 20 && b.len().is_multiple_of(4))?;
            let words: Vec<u32> = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|&chunk| u32::from_le_bytes(chunk))
                .collect();
            wgpu::ShaderModuleDescriptorPassthrough {
                label: Some("RuntimeShader Precompiled SPIR-V"),
                spirv: Some(Cow::Owned(words)),
                ..Default::default()
            }
        }
        _ => return None,
    };
    // SAFETY: `precompiled` bytecode was generated and validated at build time
    // against Cranpose's fixed RuntimeShader bind group layout.
    #[expect(unsafe_code, reason = "wgpu passthrough loads precompiled bytecode")]
    let module = unsafe { device.create_shader_module_passthrough(desc) };
    log::info!(
        "[module-precompiled] {:x} {:.1}ms on {}",
        precompiled.library_hash,
        started.elapsed().as_secs_f64() * 1000.0,
        std::thread::current().name().unwrap_or("unnamed thread"),
    );
    Some(module)
}

pub(crate) fn prebuilt_metal_archive_active(device: &wgpu::Device) -> bool {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        // SAFETY: `device` is an active wgpu Metal device and the HAL guard is
        // only read synchronously within this call.
        #[expect(unsafe_code, reason = "read-only query on the active Metal HAL device")]
        let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() };
        hal.is_some_and(|dev| wgpu::hal::metal::has_active_prebuilt_binary_archive(&dev))
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = device;
        false
    }
}

pub(crate) fn has_prebuilt_metal_pipeline(
    device: &wgpu::Device,
    backend: wgpu::Backend,
    shader: &cranpose_ui_graphics::RuntimeShader,
    overrides_hash: u64,
    forced_hash: u64,
) -> bool {
    if backend != wgpu::Backend::Metal || forced_hash != 0 {
        return false;
    }
    crate::precompiled_shaders::lookup_precompiled(
        shader.source_hash(),
        overrides_hash,
        shader.precompiled(),
    )
    .is_some_and(|pre| pre.metallib.is_some() && pre.metal_binary_archive)
        && prebuilt_metal_archive_active(device)
}

/// Returns the active Metal GPU architecture name (for example `"applegpu_g17g"`).
#[cfg(feature = "test-support")]
pub fn metal_gpu_architecture(device: &wgpu::Device) -> Option<String> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        // SAFETY: `device` is an active wgpu Metal device and the HAL guard is
        // only read synchronously within this call.
        #[expect(unsafe_code, reason = "read-only query on the active Metal HAL device")]
        let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() }?;
        wgpu::hal::metal::device_gpu_architecture(&hal)
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = device;
        None
    }
}

#[cfg(test)]
#[path = "tests/pipeline_disk_cache_tests.rs"]
mod tests;
