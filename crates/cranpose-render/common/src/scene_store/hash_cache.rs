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
    carried_update: Option<SceneUpdate>,
    carried_count: u32,
}

impl HashCache {
    // Drops the hashes of the record at `index`, which leaves its row.
    pub(super) fn remove(&mut self, index: usize) {
        let entries = self.entries.get_mut();
        if !entries.is_empty()
            && let Some(removed) = entries.remove(&row(index))
            && self.carried_update == Some(removed.rev)
        {
            self.carried_count = self.carried_count.saturating_sub(1);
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
        self.carried_update = None;
        self.carried_count = 0;
    }

    #[inline]
    pub(super) fn has_carried(&self, update: SceneUpdate) -> bool {
        self.carried_update == Some(update) && self.carried_count > 0
    }

    // Drops an entry carried forward in `update` when a later mutation in the
    // same update changes the record or one of its descendants.
    pub(super) fn invalidate_carried(&mut self, index: usize, update: SceneUpdate) -> bool {
        if !self.has_carried(update) {
            return false;
        }
        let key = row(index);
        let entries = self.entries.get_mut();
        if entries.get(&key).is_some_and(|entry| entry.rev == update) {
            entries.remove(&key);
            self.carried_count = self.carried_count.saturating_sub(1);
            return true;
        }
        false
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
            if self.carried_update == Some(next_rev) {
                self.carried_count = self.carried_count.saturating_add(1);
            } else {
                self.carried_update = Some(next_rev);
                self.carried_count = 1;
            }
        }
    }

    pub(super) fn heap_bytes(&self) -> usize {
        // A table keeps one control byte beside each slot.
        self.entries.borrow().capacity() * (size_of::<(u32, Entry)>() + 1)
    }
}

fn row(index: usize) -> u32 {
    u32::try_from(index).expect("fewer than 2^32 records")
}
