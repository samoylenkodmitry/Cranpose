// The raster cache hashes of the records a reader asked for, each kept with
// the subtree revision it was worked out at: a change to the record or to a
// record beneath it raises that revision, which leaves the hashes stale.
// Only isolated layers and the records beneath them are hashed, so the
// cache keeps no row for every other record.

use std::{cell::RefCell, mem::size_of};

use cranpose_core::{RecordId, SceneUpdate, collections::map::HashMap};

use super::{SceneStore, content_hash::hash_optional_render_effect};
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
}

impl HashCache {
    // Drops the hashes of the record at `index`, which leaves its row.
    pub(super) fn remove(&mut self, index: usize) {
        let entries = self.entries.get_mut();
        if !entries.is_empty() {
            entries.remove(&row(index));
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
    }

    // Drops the hashes of the record at `index` when the update in progress,
    // `update`, carried them forward. Returns whether it did.
    fn drop_carried(&mut self, index: usize, update: SceneUpdate) -> bool {
        let key = row(index);
        let entries = self.entries.get_mut();
        let carried = entries.get(&key).is_some_and(|entry| entry.rev == update);
        if carried {
            entries.remove(&key);
        }
        carried
    }

    fn holds(&self, index: usize, rev: SceneUpdate) -> bool {
        self.entries
            .borrow()
            .get(&row(index))
            .is_some_and(|entry| entry.rev == rev)
    }

    // Moves the hashes of the record at `index` to the revision `next`, with
    // `effect` as the hash of its effect.
    fn carry(&mut self, index: usize, next: SceneUpdate, effect: u64) {
        if let Some(entry) = self.entries.get_mut().get_mut(&row(index)) {
            entry.rev = next;
            entry.direct.effect = effect;
        }
    }

    pub(super) fn heap_bytes(&self) -> usize {
        // A table keeps one control byte beside each slot.
        self.entries.borrow().capacity() * (size_of::<(u32, Entry)>() + 1)
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SceneStore {
    // Carries the hashes of the record at `index`, worked out at its subtree
    // revision `held`, across the change that the update in progress noted for
    // it. The change left what the record itself draws: it moved the record,
    // or changed its opacity on its parent or the parameters of its effect.
    pub(super) fn carry_hashes(&mut self, index: usize, held: SceneUpdate) {
        let update = self.update();
        if held == update || !self.hashes.holds(index, held) {
            return;
        }
        let id = RecordId::from_index(index).expect("a row is a record");
        let effect = hash_optional_render_effect(self.layer(id).effect());
        self.hashes.carry(index, update, effect);
        self.tree[index].states.mark_hashes_carried();
    }

    // Drops the hashes that the update in progress carried forward for the
    // record at `index`, as a later change of the same update beneath or of
    // the record leaves them stale. Returns whether it held any.
    #[inline]
    pub(super) fn drop_carried_hashes(&mut self, index: usize) -> bool {
        self.tree[index].states.hashes_carried() && self.forget_carried_hashes(index)
    }

    #[cold]
    #[inline(never)]
    fn forget_carried_hashes(&mut self, index: usize) -> bool {
        self.tree[index].states.forget_hashes_carried();
        self.hashes.drop_carried(index, self.update())
    }
}

fn row(index: usize) -> u32 {
    u32::try_from(index).expect("fewer than 2^32 records")
}
