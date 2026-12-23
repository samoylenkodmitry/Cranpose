// The raster cache hashes of the records a reader asked for, each kept with
// the subtree revision it was worked out at: a change to the record or to a
// record beneath it raises that revision, which leaves the hashes stale.
// Only isolated layers and the records beneath them are hashed, so the
// cache keeps no row for every other record.

use std::{cell::RefCell, mem::size_of};

use cranpose_core::{SceneUpdate, collections::map::HashMap};

use crate::raster_cache::LayerRasterCacheHashes;

const HAS_DIRECT: u8 = 1 << 0;
const HAS_TRANSLATED: u8 = 1 << 1;

#[derive(Clone, Copy)]
struct Entry {
    rev: SceneUpdate,
    present: u8,
    direct: LayerRasterCacheHashes,
    translated_content: u64,
}

impl Entry {
    fn empty(rev: SceneUpdate) -> Self {
        Self {
            rev,
            present: 0,
            direct: LayerRasterCacheHashes {
                target_content: 0,
                effect: 0,
            },
            translated_content: 0,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct HashCache {
    entries: RefCell<HashMap<u32, Entry>>,
    carried: CarriedMarks,
}

// The records whose entry `update` carried forward, a bit each: every record
// that changes asks for its own.
#[derive(Clone, Default)]
struct CarriedMarks {
    update: Option<SceneUpdate>,
    words: Vec<u64>,
}

impl CarriedMarks {
    #[inline]
    fn contains(&self, index: usize, update: SceneUpdate) -> bool {
        self.update == Some(update)
            && self
                .words
                .get(index / 64)
                .is_some_and(|word| word >> (index % 64) & 1 != 0)
    }

    fn insert(&mut self, index: usize, update: SceneUpdate) {
        if self.update != Some(update) {
            self.clear();
            self.update = Some(update);
        }
        let word = index / 64;
        if self.words.len() <= word {
            self.words.resize(word + 1, 0);
        }
        self.words[word] |= 1 << (index % 64);
    }

    fn remove(&mut self, index: usize) {
        if let Some(word) = self.words.get_mut(index / 64) {
            *word &= !(1 << (index % 64));
        }
    }

    fn clear(&mut self) {
        self.update = None;
        self.words.clear();
    }
}

impl HashCache {
    // Drops the hashes of the record at `index`, which leaves its row.
    pub(super) fn remove(&mut self, index: usize) {
        let entries = self.entries.get_mut();
        if !entries.is_empty() {
            entries.remove(&row(index));
            self.carried.remove(index);
        }
    }

    // The hashes of the record at `index`, whose subtree revision is
    // `subtree_rev`, worked out by `work_out` when the cache holds none of
    // that revision. `work_out` asks for the hashes of the records beneath,
    // so no borrow of the cache spans it.
    pub(super) fn hashes(
        &self,
        index: usize,
        subtree_rev: SceneUpdate,
        work_out: impl FnOnce() -> LayerRasterCacheHashes,
    ) -> LayerRasterCacheHashes {
        let key = row(index);
        if let Some(entry) = self.cached(key, subtree_rev, HAS_DIRECT) {
            return entry.direct;
        }
        let hashes = work_out();
        self.store(key, subtree_rev, HAS_DIRECT, |entry| entry.direct = hashes);
        hashes
    }

    // Content hash of the record at `index` with motion suppressed under a
    // translated context, memoized beside the direct hashes.
    pub(super) fn translated_content(
        &self,
        index: usize,
        subtree_rev: SceneUpdate,
        work_out: impl FnOnce() -> u64,
    ) -> u64 {
        let key = row(index);
        if let Some(entry) = self.cached(key, subtree_rev, HAS_TRANSLATED) {
            return entry.translated_content;
        }
        let content = work_out();
        self.store(key, subtree_rev, HAS_TRANSLATED, |entry| {
            entry.translated_content = content;
        });
        content
    }

    fn cached(&self, key: u32, subtree_rev: SceneUpdate, flag: u8) -> Option<Entry> {
        self.entries
            .borrow()
            .get(&key)
            .copied()
            .filter(|entry| entry.rev == subtree_rev && (entry.present & flag) != 0)
    }

    fn store(&self, key: u32, subtree_rev: SceneUpdate, flag: u8, update: impl FnOnce(&mut Entry)) {
        let mut entries = self.entries.borrow_mut();
        let entry = entries
            .entry(key)
            .or_insert_with(|| Entry::empty(subtree_rev));
        if entry.rev != subtree_rev {
            *entry = Entry::empty(subtree_rev);
        }
        update(entry);
        entry.present |= flag;
    }

    pub(super) fn clear(&mut self) {
        self.entries.get_mut().clear();
        self.carried.clear();
    }

    // Whether `update` carried the entry of the record at `index` forward.
    #[inline]
    pub(super) fn carries(&self, index: usize, update: SceneUpdate) -> bool {
        self.carried.contains(index, update)
    }

    // Drops an entry carried forward in `update` when a later mutation in the
    // same update changes the record or one of its descendants.
    #[inline]
    pub(super) fn invalidate_carried(&mut self, index: usize, update: SceneUpdate) -> bool {
        let carries = self.carries(index, update);
        if carries {
            self.drop_carried(index);
        }
        carries
    }

    #[cold]
    fn drop_carried(&mut self, index: usize) {
        self.entries.get_mut().remove(&row(index));
        self.carried.remove(index);
    }

    // Carries a record's cached `target_content` and `translated_content`
    // hashes forward across an update that changed only the record's outer
    // composite properties (transform, composite opacity, or effect
    // parameters) without changing what the record itself draws.
    pub(super) fn advance_composite_only(
        &mut self,
        index: usize,
        prev_rev: SceneUpdate,
        next_rev: SceneUpdate,
        effect_hash: impl FnOnce() -> u64,
    ) {
        if prev_rev == next_rev {
            return;
        }
        let entries = self.entries.get_mut();
        if let Some(entry) = entries.get_mut(&row(index))
            && entry.rev == prev_rev
        {
            entry.rev = next_rev;
            if (entry.present & HAS_DIRECT) != 0 {
                entry.direct.effect = effect_hash();
            }
            self.carried.insert(index, next_rev);
        }
    }

    pub(super) fn heap_bytes(&self) -> usize {
        // A table keeps one control byte beside each slot.
        self.entries.borrow().capacity() * (size_of::<(u32, Entry)>() + 1)
            + self.carried.words.capacity() * size_of::<u64>()
    }
}

fn row(index: usize) -> u32 {
    u32::try_from(index).expect("fewer than 2^32 records")
}
