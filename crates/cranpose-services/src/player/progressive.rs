//! Media files that arrive by parts while somebody reads them.

mod cursors;
mod demand;
mod download;

use std::{
    collections::BTreeMap,
    fmt, io,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};

use cursors::{Cursors, most_in_memory};
pub use demand::{MediaDemand, WrongPartLength};
pub use download::MediaDownload;
use web_time::Instant;

use super::cache::{Limit, MediaCache, PartFile, PartGrid, PartSet};
use crate::media::MediaByteSource;

/// A file that arrives by parts while players and downloads read it.
///
/// A [`MediaCache`] opens it and keeps its parts. All handles to one file share the parts, so a
/// player and a [`download`](Self::download) never bring a part twice, and neither does the next
/// run of the app. The network side of the application takes the [`MediaDemand`], asks it for the
/// next missing part and gives it the bytes.
///
/// A player reads the file through [`MediaItem::from_source`](crate::MediaItem::from_source).
#[derive(Clone)]
pub struct ProgressiveMedia(Arc<Readers>);

// Cache jobs own the bytes until pending saves finish. Only players and downloads
// own this group, so a queued write cannot extend a network request. A job that
// tells the producer of a change takes the callback without the group.
struct Readers {
    media: Arc<Shared>,
    changed: Arc<Changed>,
}

impl Drop for Readers {
    fn drop(&mut self) {
        if let Some(callback) = self.changed.replace(None) {
            callback();
        }
    }
}

type Callback = Arc<dyn Fn() + Send + Sync>;

// How the producer of a group hears of a change.
#[derive(Default)]
struct Changed(Mutex<Option<Callback>>);

impl Changed {
    fn replace(&self, callback: Option<Callback>) -> Option<Callback> {
        std::mem::replace(
            &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner),
            callback,
        )
    }

    fn notify(&self) {
        let callback = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(callback) = callback {
            callback();
        }
    }
}

pub(super) struct Shared {
    key: String,
    grid: PartGrid,
    cache: MediaCache,
    file: PartFile,
    state: Mutex<State>,
    arrived: Condvar,
}

struct State {
    // The parts that did not reach the disk yet, or that it does not take.
    fresh: BTreeMap<u64, Arc<[u8]>>,
    stored: PartSet,
    cursors: Cursors,
    downloads: usize,
    saving: bool,
    // How often the stored parts went away.
    losses: u64,
    whole: bool,
    readers: Weak<Readers>,
    changed: Arc<Changed>,
    demanded: bool,
    failure: Option<String>,
}

// Why a part does not reach the disk.
pub(super) enum Unsaved {
    Full,
    Broken(io::Error),
}

impl fmt::Debug for ProgressiveMedia {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ProgressiveMedia")
            .field("size", &self.size())
            .field("loaded_bytes", &self.loaded_bytes())
            .finish_non_exhaustive()
    }
}

impl PartialEq for ProgressiveMedia {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ProgressiveMedia {}

impl ProgressiveMedia {
    pub(super) fn open(
        cache: MediaCache,
        key: String,
        (file, stored): (PartFile, PartSet),
    ) -> Self {
        let whole = stored.is_full();
        Self::from_shared(Arc::new(Shared {
            key,
            grid: stored.grid(),
            cache,
            file,
            state: Mutex::new(State {
                fresh: BTreeMap::new(),
                stored,
                cursors: Cursors::default(),
                downloads: 0,
                saving: true,
                losses: 0,
                whole,
                readers: Weak::new(),
                changed: Arc::default(),
                demanded: false,
                failure: None,
            }),
            arrived: Condvar::new(),
        }))
    }

    pub(super) fn from_shared(shared: Arc<Shared>) -> Self {
        let mut state = shared.lock();
        if let Some(readers) = state.readers.upgrade() {
            return Self(readers);
        }
        let readers = Arc::new(Readers {
            media: Arc::clone(&shared),
            changed: Arc::default(),
        });
        state.readers = Arc::downgrade(&readers);
        state.changed = Arc::clone(&readers.changed);
        state.cursors = Cursors::default();
        state.demanded = false;
        state.failure = None;
        drop(state);
        Self(readers)
    }

    pub(super) fn shared(&self) -> &Arc<Shared> {
        &self.0.media
    }

    /// The bytes of the whole file.
    #[must_use]
    pub fn size(&self) -> u64 {
        self.shared().grid.size
    }

    /// The bytes that are here.
    #[must_use]
    pub fn loaded_bytes(&self) -> u64 {
        let state = self.shared().lock();
        let fresh: u64 = state
            .fresh
            .keys()
            .map(|part| self.shared().grid.len_of(*part))
            .sum();
        state.stored.bytes() + fresh
    }

    /// Whether the whole file is in the cache.
    #[must_use]
    pub fn is_whole(&self) -> bool {
        self.shared().lock().whole
    }

    /// The whole file on the disk, or `None` while parts are missing. The file stays there at
    /// least as long as this handle.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn path(&self) -> Option<&std::path::Path> {
        self.is_whole().then(|| self.shared().file.path())
    }

    /// Why the missing parts do not come.
    #[must_use]
    pub fn failure(&self) -> Option<String> {
        self.shared().lock().failure.clone()
    }

    /// The side of the network, or `None` while another owner has it.
    ///
    /// Taking it forgets an earlier failure.
    #[must_use]
    pub fn take_demand(&self) -> Option<MediaDemand> {
        let mut state = self.shared().lock();
        if std::mem::replace(&mut state.demanded, true) {
            return None;
        }
        state.failure = None;
        drop(state);
        Some(MediaDemand::new(&self.0))
    }

    /// Asks for all missing parts of the file. A player still gets its next parts first.
    ///
    /// The file can be larger than the limit of the cache. Dropping the last [`MediaDownload`]
    /// pauses the work, and the parts stay.
    #[must_use]
    pub fn download(&self) -> MediaDownload {
        MediaDownload::start(self.clone())
    }
}

impl MediaByteSource for ProgressiveMedia {
    fn size(&self) -> u64 {
        Self::size(self)
    }

    fn read_at(&self, offset: u64, out: &mut [u8], patience: Duration) -> io::Result<usize> {
        self.shared().read_at(offset, out, patience)
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn key(&self) -> &str {
        &self.key
    }

    pub(super) fn grid(&self) -> PartGrid {
        self.grid
    }

    pub(super) fn touch(&self) {
        self.file.touch();
    }

    fn read_at(&self, offset: u64, out: &mut [u8], patience: Duration) -> io::Result<usize> {
        if out.is_empty() || offset >= self.grid.size {
            return Ok(0);
        }
        let part = self.grid.part_at(offset);
        let within = offset - self.grid.start(part);
        let rest = self.grid.len_of(part) - within;
        let len = usize::try_from(rest).map_or(out.len(), |rest| rest.min(out.len()));
        let within = usize::try_from(within).map_err(io::Error::other)?;
        let out = &mut out[..len];
        let deadline = Instant::now() + patience;
        let mut state = self.lock();
        state.cursors.follow(offset, self.grid);
        let mut requested = false;
        loop {
            if let Some(bytes) = state.fresh.get(&part) {
                out.copy_from_slice(&bytes[within..within + len]);
                break;
            }
            if state.stored.contains(part) {
                let losses = state.losses;
                drop(state);
                let read = self.file.read(offset, out);
                if let Err(error) = &read
                    && self.cache.lose(self, losses)
                {
                    log::warn!("media cache: cannot read part {part}: {error}");
                }
                state = self.lock();
                // A file that went away meanwhile gives holes in place of its parts.
                if read.is_ok() && state.losses == losses {
                    break;
                }
                continue;
            }
            if let Some(reason) = &state.failure {
                return Err(io::Error::other(reason.clone()));
            }
            if !requested {
                requested = true;
                drop(state);
                self.notify_demand();
                state = self.lock();
                // The producer may have supplied the bytes during the callback.
                continue;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            state = self
                .arrived
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state.cursors.advance(offset, len as u64);
        let next = len as u64 == rest && !state.whole;
        drop(state);
        if next {
            self.notify_demand();
        }
        Ok(len)
    }

    fn deliver(self: &Arc<Self>, part: u64, bytes: Arc<[u8]>) {
        let mut state = self.lock();
        if state.has(part) {
            return;
        }
        state.fresh.insert(part, bytes);
        let saving = state.saving;
        if !saving {
            state.forget_far_parts(self.grid);
        }
        drop(state);
        self.arrived.notify_all();
        if saving {
            self.cache.save(self, part);
        }
    }

    // Writes a part that just came. The cache calls it on its own thread.
    pub(super) fn save(&self, part: u64) {
        while !self.settle(part) {}
    }

    // Returns whether the part needs no other try. It needs one when the stored parts went away or
    // when a download began during this one.
    fn settle(&self, part: u64) -> bool {
        let state = self.lock();
        let Some(bytes) = state.fresh.get(&part).map(Arc::clone) else {
            return true;
        };
        let (limit, losses) = (state.limit(), state.losses);
        drop(state);
        let written = self.write(part, &bytes, limit);
        let mut state = self.lock();
        match written {
            Ok(()) if state.losses != losses => {
                drop(state);
                self.cache.release(self, bytes.len() as u64);
                return false;
            }
            Ok(()) => {
                state.fresh.remove(&part);
                state.stored.insert(part);
                let full = state.stored.is_full();
                drop(state);
                if full {
                    self.cache.finish(self);
                }
            }
            Err(Unsaved::Full) if state.limit() != limit => return false,
            // A player goes on without the disk. A download cannot.
            Err(reason) => {
                state.saving = false;
                if let Unsaved::Broken(error) = reason
                    && state.downloads > 0
                {
                    state.failure = Some(format!("the disk does not take the file: {error}"));
                }
                state.forget_far_parts(self.grid);
                drop(state);
            }
        }
        self.arrived.notify_all();
        self.notify_demand();
        true
    }

    fn write(&self, part: u64, bytes: &[u8], limit: Limit) -> Result<(), Unsaved> {
        let len = bytes.len() as u64;
        self.cache.admit(self, len, limit)?;
        self.file.write(part, bytes).map_err(|error| {
            log::warn!("media cache: cannot keep part {part}: {error}");
            self.cache.release(self, len);
            Unsaved::Broken(error)
        })
    }

    // How often the stored parts went away.
    pub(super) fn losses(&self) -> u64 {
        self.lock().losses
    }

    // Removes the parts on the disk. Whoever reads the item goes on with the parts that come
    // again. The cache calls it under its lock, so it counts the bytes of the same parts. The
    // state stays locked meanwhile: a read of the next file, which has holes, then sees the loss.
    pub(super) fn forget_stored(&self) {
        let mut state = self.lock();
        self.file.discard();
        state.stored = PartSet::empty(self.grid);
        state.whole = false;
        state.losses += 1;
    }

    // Marks the file as whole, if it still is, and tells the readers.
    pub(super) fn note_whole(&self) -> bool {
        let mut state = self.lock();
        state.whole = state.stored.is_full();
        if state.whole {
            self.file.finish();
        }
        state.whole
    }

    fn notify_demand(&self) {
        let changed = Arc::clone(&self.lock().changed);
        changed.notify();
    }

    fn fail(&self, reason: String) {
        self.lock().failure = Some(reason);
        self.arrived.notify_all();
        self.notify_demand();
    }
}

impl State {
    fn has(&self, part: u64) -> bool {
        self.stored.contains(part) || self.fresh.contains_key(&part)
    }

    fn limit(&self) -> Limit {
        if self.downloads > 0 {
            Limit::Yields
        } else {
            Limit::Holds
        }
    }

    fn forget_far_parts(&mut self, grid: PartGrid) {
        while self.fresh.len() > most_in_memory(grid)
            && let Some(far) = self
                .fresh
                .keys()
                .copied()
                .max_by_key(|part| self.cursors.distance(*part, grid))
        {
            self.fresh.remove(&far);
        }
    }
}
