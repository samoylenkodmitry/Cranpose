//! Opt-in byte-bounded LRU media cache for feed preloading, streaming and offline playback.

#[cfg(not(target_arch = "wasm32"))]
mod disk;
#[cfg(target_arch = "wasm32")]
mod memory;
mod parts;

use std::{
    io,
    sync::{
        Arc, OnceLock, Weak,
        atomic::Ordering,
        mpsc::{Receiver, Sender, channel},
    },
};

use cranpose_core::collections::map::{HashMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use disk as storage;
#[cfg(target_arch = "wasm32")]
use memory as storage;
use parking_lot::Mutex;
pub(super) use parts::{PartGrid, PartSet};
use portable_atomic::AtomicU64;
use sha2::{Digest, Sha256};
pub(super) use storage::PartFile;

use super::progressive::{ProgressiveMedia, Shared, Unsaved};
use crate::media::MediaItem;

/// Error returned by [`MediaCache`] operations.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MediaCacheError {
    /// Filesystem read, write, or directory creation failed.
    #[error("media cache I/O error: {0}")]
    Io(String),
    /// A single media payload exceeded the cache's total `max_bytes` limit.
    #[error("media entry ({size} bytes) exceeds cache budget ({max_bytes} bytes)")]
    EntryTooLarge {
        /// Size of the rejected entry in bytes.
        size: u64,
        /// Configured maximum cache capacity in bytes.
        max_bytes: u64,
    },
}

/// Usage and eviction telemetry snapshot for a [`MediaCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MediaCacheStats {
    /// Number of cached media entries currently stored, with the ones that have gaps.
    pub entry_count: usize,
    /// Total cached payload bytes currently stored.
    pub total_bytes: u64,
    /// Configured upper byte limit.
    pub max_bytes: u64,
    /// Cumulative cache lookups that found a stored entry.
    pub hits: u64,
    /// Cumulative cache lookups that missed.
    pub misses: u64,
    /// Cumulative entries evicted under LRU byte pressure.
    pub evictions: u64,
}

struct CacheState {
    retained: HashSet<String>,
    max_bytes: u64,
    entries: HashMap<String, Entry>,
    total_bytes: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
}

struct Entry {
    stored: storage::StoredEntry,
    // The handles that read the item or bring its parts. Such an item stays.
    live: Weak<Shared>,
}

struct CacheInner {
    store: storage::Store,
    clock: AtomicU64,
    // Whoever has it can take the lock of an item. Nobody asks for it under the lock of an item.
    state: Mutex<CacheState>,
    saver: OnceLock<Option<Sender<Job>>>,
}

// Whether an item can go over the limit of the cache. Only a download asks for that.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Limit {
    Holds,
    Yields,
}

// What the thread of the cache does.
enum Job {
    Save(Arc<Shared>, u64),
    Touch(Arc<Shared>),
}

/// Opt-in byte-bounded LRU media cache supporting feed preloading, streaming and offline playback.
///
/// On native platforms, cached media payloads persist across restarts under the configured cache
/// directory and resolve to `file://` [`MediaItem`]s. On `wasm32`, entries are held in a
/// byte-bounded in-memory LRU store resolving to in-memory [`MediaItem`]s.
///
/// [`open_media`](Self::open_media) keeps an item that arrives by parts. The other calls see such
/// an item once it is whole, except that [`Self::stored_bytes`] also counts partial files.
#[derive(Clone)]
pub struct MediaCache {
    inner: Arc<CacheInner>,
}

impl PartialEq for MediaCache {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for MediaCache {}

impl MediaCache {
    /// Opens or creates a persistent disk-backed [`MediaCache`] under `directory` capped at
    /// `max_bytes`, immediately evicting least-recently-used files if existing entries exceed the
    /// budget.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open(
        directory: impl Into<std::path::PathBuf>,
        max_bytes: u64,
    ) -> Result<Self, MediaCacheError> {
        Self::open_retaining(directory, max_bytes, std::iter::empty::<&str>())
    }

    /// Opens a disk cache with URI protection in place before the first eviction.
    ///
    /// Pass the saved download queue here to keep partial files across restarts.
    /// See [`Self::set_retained`] for handling queue changes after opening.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_retaining(
        directory: impl Into<std::path::PathBuf>,
        max_bytes: u64,
        uris: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<Self, MediaCacheError> {
        let (store, existing) = storage::Store::open(directory.into())?;
        let cache = Self::with_store(store, max_bytes, existing);
        cache.set_retained(uris);
        cache.inner.state.lock().make_room(0);
        Ok(cache)
    }

    /// Creates an in-memory byte-bounded [`MediaCache`] on `wasm32`.
    #[cfg(target_arch = "wasm32")]
    pub fn in_memory(max_bytes: u64) -> Self {
        Self::with_store(storage::Store, max_bytes, Vec::new())
    }

    fn with_store(
        store: storage::Store,
        max_bytes: u64,
        existing: Vec<(String, storage::StoredEntry)>,
    ) -> Self {
        let total_bytes = existing.iter().map(|(_, entry)| entry.byte_len).sum();
        let last_access = existing.iter().map(|(_, entry)| entry.last_access).max();
        let entries = existing
            .into_iter()
            .map(|(key, stored)| (key, Entry::new(stored)))
            .collect();
        Self {
            inner: Arc::new(CacheInner {
                store,
                clock: AtomicU64::new(last_access.unwrap_or(1).saturating_add(1)),
                state: Mutex::new(CacheState {
                    entries,
                    retained: HashSet::default(),
                    max_bytes,
                    total_bytes,
                    hits: 0,
                    misses: 0,
                    evictions: 0,
                }),
                saver: OnceLock::new(),
            }),
        }
    }

    /// Replaces the URIs exempt from automatic eviction across all clones.
    ///
    /// Protection covers future writes as well as stored parts. Removing a URI
    /// makes it eligible on the next eviction. Explicit [`Self::clear`] and
    /// [`Self::remove`] still remove its data.
    pub fn set_retained(&self, uris: impl IntoIterator<Item = impl AsRef<str>>) {
        let keys = uris
            .into_iter()
            .map(|uri| cache_key(uri.as_ref()))
            .collect();
        self.inner.state.lock().retained = keys;
    }

    /// Changes the byte budget across all clones and immediately applies it.
    ///
    /// Evicts the least recently used eligible items first. Active readers
    /// and retained URIs may keep [`MediaCacheStats::total_bytes`] above the
    /// budget. This can remove files on disk, so call it off the UI thread.
    pub fn set_max_bytes(&self, max_bytes: u64) {
        let mut state = self.inner.state.lock();
        state.max_bytes = max_bytes;
        state.make_room(0);
    }

    /// Cache directory path on native targets.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn directory(&self) -> &std::path::Path {
        self.inner.store.directory()
    }

    /// Opens the item `uri` of `size` bytes, which arrives in parts of `part_bytes`.
    ///
    /// The parts that an earlier playback or download left here are there at once. While a handle
    /// to the item lives, a second call returns the same item. The cache does not evict it then.
    /// It evicts others when a new part needs the place.
    pub fn open_media(&self, uri: &str, size: u64, part_bytes: u64) -> ProgressiveMedia {
        let key = cache_key(uri);
        let grid = PartGrid::new(size, part_bytes);
        let access = self.next_access();
        let mut state = self.inner.state.lock();
        let live = state
            .entries
            .get(&key)
            .and_then(|entry| entry.live.upgrade());
        if let Some(live) = live.filter(|live| live.grid() == grid) {
            drop(state);
            return ProgressiveMedia::from_shared(live);
        }
        // An item that nobody reads and that got no part leaves no trace.
        state
            .entries
            .retain(|_, entry| entry.stored.byte_len > 0 || entry.is_live());
        let (file, parts) = self.inner.store.part_file(&key, grid);
        let mut stored = self.inner.store.entry(&key, access);
        stored.byte_len = parts.bytes();
        stored.whole = parts.is_full();
        let media = ProgressiveMedia::open(self.clone(), key.clone(), (file, parts));
        let entry = Entry {
            stored,
            live: Arc::downgrade(media.shared()),
        };
        state.insert(key, entry);
        drop(state);
        self.send(Job::Touch(Arc::clone(media.shared())));
        media
    }

    /// Stores `bytes` for `uri`, evicting least-recently-used entries as needed to stay within
    /// `max_bytes`.
    pub fn put_bytes(&self, uri: &str, bytes: &[u8]) -> Result<(), MediaCacheError> {
        let size = bytes.len() as u64;
        let max_bytes = self.inner.state.lock().max_bytes;
        if size > max_bytes {
            return Err(MediaCacheError::EntryTooLarge { size, max_bytes });
        }
        let key = cache_key(uri);
        let access = self.next_access();
        let stored = self.inner.store.write_whole(&key, bytes, access)?;
        let mut state = self.inner.state.lock();
        state.insert(key, Entry::new(stored));
        state.make_room(0);
        Ok(())
    }

    /// Returns the cached payload bytes of `uri`, including saved parts of a
    /// download. An absent or cleared item gives `None`. This query preserves
    /// eviction order and lookup counters.
    pub fn stored_bytes(&self, uri: &str) -> Option<u64> {
        let key = cache_key(uri);
        let (whole, bytes) = self
            .inner
            .state
            .lock()
            .entries
            .get(&key)
            .map(|entry| (entry.stored.whole, entry.stored.byte_len))?;
        (whole || bytes > 0).then_some(bytes)
    }

    /// Whether all of `uri` is currently stored in the cache (does not alter hit/miss counters).
    pub fn contains(&self, uri: &str) -> bool {
        let state = self.inner.state.lock();
        state
            .entries
            .get(&cache_key(uri))
            .is_some_and(|entry| entry.stored.whole)
    }

    /// Returns the local cached file path for `uri`, updating its LRU recency.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn lookup_path(&self, uri: &str) -> Option<std::path::PathBuf> {
        self.look_up(uri, |stored| stored.path().to_path_buf())
    }

    /// Resolves `item` against the cache: on a cache hit, returns a [`MediaItem`] backed by the
    /// cached local file or bytes while preserving metadata, MIME type, clipping, and subtitles;
    /// on a miss, returns `item` cloned unchanged.
    pub fn resolve_media_item(&self, item: &MediaItem) -> MediaItem {
        self.look_up(&item.uri, |stored| stored.resolve(item))
            .unwrap_or_else(|| item.clone())
    }

    fn look_up<T>(&self, uri: &str, found: impl FnOnce(&storage::StoredEntry) -> T) -> Option<T> {
        let access = self.next_access();
        let mut state = self.inner.state.lock();
        let entry = state
            .entries
            .get_mut(&cache_key(uri))
            .filter(|entry| entry.stored.whole);
        let answer = entry.map(|entry| {
            entry.stored.last_access = access;
            found(&entry.stored)
        });
        let count = if answer.is_some() {
            &mut state.hits
        } else {
            &mut state.misses
        };
        *count = count.saturating_add(1);
        answer
    }

    /// Removes the cached entry for `uri`, if present. Whoever reads the item goes on with the
    /// parts that still come.
    pub fn remove(&self, uri: &str) {
        let key = cache_key(uri);
        let mut state = self.inner.state.lock();
        let Some(entry) = state.entries.get_mut(&key) else {
            return;
        };
        let bytes = entry.stored.byte_len;
        if !entry.discard() {
            state.entries.remove(&key);
        }
        state.total_bytes = state.total_bytes.saturating_sub(bytes);
    }

    /// Removes all cached entries and resets total stored bytes to zero. Whoever reads an item
    /// goes on with the parts that still come.
    pub fn clear(&self) {
        let mut state = self.inner.state.lock();
        state.total_bytes = 0;
        state.entries.retain(|_, entry| entry.discard());
    }

    /// Clears cached data except the URIs protected by [`Self::set_retained`].
    /// Readers of removed items can continue as new parts arrive.
    pub fn clear_unretained(&self) {
        let mut state = self.inner.state.lock();
        let CacheState {
            entries,
            retained,
            total_bytes,
            ..
        } = &mut *state;
        *total_bytes = 0;
        entries.retain(|key, entry| {
            if retained.contains(key) {
                *total_bytes += entry.stored.byte_len;
                true
            } else {
                entry.discard()
            }
        });
    }

    /// Current entry count, stored byte total, hit/miss, and eviction counters.
    pub fn stats(&self) -> MediaCacheStats {
        let state = self.inner.state.lock();
        MediaCacheStats {
            entry_count: state
                .entries
                .values()
                .filter(|entry| entry.stored.byte_len > 0)
                .count(),
            total_bytes: state.total_bytes,
            max_bytes: state.max_bytes,
            hits: state.hits,
            misses: state.misses,
            evictions: state.evictions,
        }
    }

    // Takes the place for `len` more bytes of `media`.
    pub(super) fn admit(&self, media: &Shared, len: u64, limit: Limit) -> Result<(), Unsaved> {
        let mut state = self.inner.state.lock();
        if !state.make_room(len) && limit == Limit::Holds {
            return Err(Unsaved::Full);
        }
        if let Some(entry) = state.entry_of(media) {
            entry.stored.byte_len += len;
            state.total_bytes += len;
            return Ok(());
        }
        drop(state);
        let replaced = io::Error::other("the cache got another file in its place");
        Err(Unsaved::Broken(replaced))
    }

    // Gives the place of `len` bytes back.
    pub(super) fn release(&self, media: &Shared, len: u64) {
        let mut state = self.inner.state.lock();
        if let Some(entry) = state.entry_of(media) {
            let len = len.min(entry.stored.byte_len);
            entry.stored.byte_len -= len;
            entry.stored.whole = false;
            state.total_bytes -= len;
        }
    }

    // The disk does not give back the parts that `media` stored since its loss number `losses`, so
    // the network brings them again. Returns whether they were still there: a clear that comes
    // first takes them itself, and the parts stored after it stay.
    pub(super) fn lose(&self, media: &Shared, losses: u64) -> bool {
        let mut state = self.inner.state.lock();
        let held = media.losses() == losses;
        if held {
            state.lose(media);
        }
        drop(state);
        held
    }

    // Notes that all parts of `media` are here, unless somebody cleared the cache meanwhile.
    pub(super) fn finish(&self, media: &Shared) {
        let mut state = self.inner.state.lock();
        let whole = media.note_whole();
        if let Some(entry) = state.entry_of(media) {
            entry.stored.whole = whole;
        }
    }

    // Writes a part of `media` on the thread of the cache.
    pub(super) fn save(&self, media: &Arc<Shared>, part: u64) {
        self.send(Job::Save(Arc::clone(media), part));
    }

    fn send(&self, job: Job) {
        let saver = self.inner.saver.get_or_init(start_saver);
        let refused = match saver {
            Some(saver) => saver.send(job).err().map(|refused| refused.0),
            None => Some(job),
        };
        // A target without threads does the work here.
        if let Some(job) = refused {
            job.run();
        }
    }

    fn next_access(&self) -> u64 {
        self.inner.clock.fetch_add(1, Ordering::AcqRel)
    }
}

impl CacheState {
    // Evicts the items that nobody used for the longest time until `len` more bytes fit. Returns
    // whether they do.
    fn make_room(&mut self, len: u64) -> bool {
        while self.total_bytes.saturating_add(len) > self.max_bytes {
            let oldest = self
                .entries
                .iter()
                .filter(|(key, entry)| {
                    entry.stored.byte_len > 0 && !entry.is_live() && !self.retained.contains(*key)
                })
                .min_by_key(|(_, entry)| entry.stored.last_access)
                .map(|(key, _)| key.clone());
            let Some(entry) = oldest.and_then(|key| self.entries.remove(&key)) else {
                break;
            };
            entry.stored.remove();
            self.total_bytes = self.total_bytes.saturating_sub(entry.stored.byte_len);
            self.evictions = self.evictions.saturating_add(1);
        }
        self.total_bytes.saturating_add(len) <= self.max_bytes
    }

    fn insert(&mut self, key: String, entry: Entry) {
        self.total_bytes = self.total_bytes.saturating_add(entry.stored.byte_len);
        if let Some(previous) = self.entries.insert(key, entry) {
            self.total_bytes = self.total_bytes.saturating_sub(previous.stored.byte_len);
        }
    }

    // Drops the stored parts of `media` and takes them out of the count.
    fn lose(&mut self, media: &Shared) {
        let Some(entry) = self.entry_of(media) else {
            return media.forget_stored();
        };
        let bytes = entry.stored.byte_len;
        entry.discard();
        self.total_bytes = self.total_bytes.saturating_sub(bytes);
    }

    // The entry of `media`, or `None` after another file took its place.
    fn entry_of(&mut self, media: &Shared) -> Option<&mut Entry> {
        let entry = self.entries.get_mut(media.key())?;
        std::ptr::eq(entry.live.as_ptr(), media).then_some(entry)
    }
}

impl Entry {
    fn new(stored: storage::StoredEntry) -> Self {
        Self {
            stored,
            live: Weak::new(),
        }
    }

    fn is_live(&self) -> bool {
        self.live.strong_count() > 0
    }

    // Removes the bytes of the item. Returns whether somebody still has the item. It then keeps
    // its entry, so the next one who opens it gets the same item.
    fn discard(&mut self) -> bool {
        let Some(live) = self.live.upgrade() else {
            self.stored.remove();
            return false;
        };
        live.forget_stored();
        self.stored.byte_len = 0;
        self.stored.whole = false;
        true
    }
}

impl Job {
    fn run(self) {
        match self {
            Self::Save(media, part) => media.save(part),
            Self::Touch(media) => media.touch(),
        }
    }
}

// The thread ends with the cache, because the cache has the only sender.
fn start_saver() -> Option<Sender<Job>> {
    let (jobs, taken): (_, Receiver<Job>) = channel();
    let started = std::thread::Builder::new()
        .name("cranpose-media-cache".into())
        .spawn(move || taken.into_iter().for_each(Job::run));
    match started {
        Ok(_) => Some(jobs),
        Err(error) => {
            log::debug!("media cache: no thread for the disk: {error}");
            None
        }
    }
}

fn cache_key(uri: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(uri.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    hex
}
