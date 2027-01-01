use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use super::types::BRANCH_PATH_ROOT;
use crate::Key;

pub(super) const NODE_SOURCE_ROOT_ID: u16 = 0;
pub(super) const NODE_SOURCE_SPILL_ID: u16 = u16::MAX;
const MAX_INTERNED_NODE_SOURCES: usize = (NODE_SOURCE_SPILL_ID - 1) as usize;

const NEAR_SLOTS: usize = 32;
// At most half the slots hold a key, so every probe ends at a vacant slot.
const NEAR_KEYS: usize = NEAR_SLOTS / 2;
// A vacant slot holds the root key and the root's id: a probe for the root
// ends at the first vacant slot with the root's id.
const VACANT: Key = BRANCH_PATH_ROOT;

#[derive(Clone, Copy)]
struct FarSlot {
    key: Key,
    id: u16,
}

impl FarSlot {
    const VACANT: Self = Self {
        key: VACANT,
        id: NODE_SOURCE_ROOT_ID,
    };
}

enum Probe {
    Found(u16),
    // The near table holds every key; the key goes into this vacant slot.
    Vacant(usize),
    // The far table holds every key.
    Far,
}

static NEXT_NODE_SOURCE_INTERNER_ID: AtomicU32 = AtomicU32::new(1);

const INLINE_NODE_SOURCES_CAP: usize = 4;

pub(super) struct NodeSourceSnapshot {
    id: u32,
    keys: Box<[Key]>,
}

#[derive(Clone, Default)]
pub(super) enum DetachedNodeSources {
    #[default]
    None,
    Inline {
        id: u32,
        len: u8,
        keys: [Key; INLINE_NODE_SOURCES_CAP],
    },
    Shared(Arc<NodeSourceSnapshot>),
}

const _: () = assert!(
    size_of::<DetachedNodeSources>() <= 40,
    "DetachedNodeSources stays at most 40 B so DetachedSubtree stays under 128 B"
);

impl DetachedNodeSources {
    #[inline]
    pub(super) fn id(&self) -> Option<u32> {
        match self {
            Self::None => None,
            Self::Inline { id, .. } => Some(*id),
            Self::Shared(snapshot) => Some(snapshot.id),
        }
    }

    #[inline]
    pub(super) fn resolve(&self, id: u16) -> Key {
        if id == NODE_SOURCE_ROOT_ID {
            return BRANCH_PATH_ROOT;
        }
        let index = usize::from(id - 1);
        match self {
            Self::None => BRANCH_PATH_ROOT,
            Self::Inline { len, keys, .. } => keys[..usize::from(*len)]
                .get(index)
                .copied()
                .unwrap_or(BRANCH_PATH_ROOT),
            Self::Shared(snapshot) => snapshot
                .keys
                .get(index)
                .copied()
                .unwrap_or(BRANCH_PATH_ROOT),
        }
    }
}

pub(super) struct NodeSourceInterner {
    id: u32,
    inline_keys: [Key; INLINE_NODE_SOURCES_CAP],
    inline_len: u8,
    overflow_keys: Vec<Key>,
    // Every key while there are at most NEAR_KEYS, probed linearly from its
    // home. Past that, the key the far table last gave for each home. Keys
    // and ids lie apart: ten bytes a slot, where a pair would take
    // sixteen.
    near_keys: [Key; NEAR_SLOTS],
    near_ids: [u16; NEAR_SLOTS],
    // Empty while the near table holds every key; past that every key,
    // probed linearly from its home, in a power of two of slots at most half
    // full.
    far: Vec<FarSlot>,
    snapshot: Option<Arc<NodeSourceSnapshot>>,
}

impl Default for NodeSourceInterner {
    fn default() -> Self {
        Self {
            id: NEXT_NODE_SOURCE_INTERNER_ID.fetch_add(1, Ordering::Relaxed),
            inline_keys: [Key(0); INLINE_NODE_SOURCES_CAP],
            inline_len: 0,
            overflow_keys: Vec::new(),
            near_keys: [VACANT; NEAR_SLOTS],
            near_ids: [NODE_SOURCE_ROOT_ID; NEAR_SLOTS],
            far: Vec::new(),
            snapshot: None,
        }
    }
}

impl NodeSourceInterner {
    #[inline]
    pub(super) fn id(&self) -> u32 {
        self.id
    }

    #[inline]
    fn len(&self) -> usize {
        usize::from(self.inline_len) + self.overflow_keys.len()
    }

    fn push_key(&mut self, key: Key) -> u16 {
        let inline_len = usize::from(self.inline_len);
        if inline_len < INLINE_NODE_SOURCES_CAP {
            self.inline_keys[inline_len] = key;
            self.inline_len += 1;
        } else {
            self.overflow_keys.push(key);
        }
        self.snapshot = None;
        u16::try_from(self.len()).expect("interned id fits in u16")
    }

    #[inline(never)]
    pub(super) fn snapshot(&mut self) -> DetachedNodeSources {
        let total = self.len();
        if total == 0 {
            return DetachedNodeSources::None;
        }
        if self.overflow_keys.is_empty() {
            return DetachedNodeSources::Inline {
                id: self.id,
                len: self.inline_len,
                keys: self.inline_keys,
            };
        }
        let id = self.id;
        let inline_keys = self.inline_keys;
        let inline_len = usize::from(self.inline_len);
        let overflow_keys = &self.overflow_keys;
        let snapshot = self.snapshot.get_or_insert_with(|| {
            let mut all = Vec::with_capacity(total);
            all.extend_from_slice(&inline_keys[..inline_len]);
            all.extend_from_slice(overflow_keys);
            Arc::new(NodeSourceSnapshot {
                id,
                keys: all.into_boxed_slice(),
            })
        });
        DetachedNodeSources::Shared(Arc::clone(snapshot))
    }

    // The key's home among `slots`, a power of two: the top bits of the key
    // times 2^64 over the golden ratio, so keys that differ in low bits alone
    // spread too.
    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the shift leaves log2(slots) bits, fewer than usize holds"
    )]
    fn home(key: Key, slots: usize) -> usize {
        ((key.0.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (u64::BITS - slots.trailing_zeros()))
            as usize)
            & (slots - 1)
    }

    #[inline]
    pub(super) fn is_full(&self) -> bool {
        self.len() >= MAX_INTERNED_NODE_SOURCES
    }

    #[inline]
    fn probe(&self, key: Key) -> Probe {
        let mut slot = Self::home(key, NEAR_SLOTS);
        loop {
            let known = self.near_keys[slot];
            if known == key {
                return Probe::Found(self.near_ids[slot]);
            }
            if known == VACANT || !self.far.is_empty() {
                break;
            }
            slot = (slot + 1) % NEAR_SLOTS;
        }
        if self.far.is_empty() {
            Probe::Vacant(slot)
        } else {
            Probe::Far
        }
    }

    // The key's id, or the vacant slot of the far table where it goes.
    #[inline]
    fn probe_far(&self, key: Key) -> Result<u16, usize> {
        let slots = self.far.len();
        let mut slot = Self::home(key, slots);
        loop {
            let known = self.far[slot];
            if known.key == key {
                return Ok(known.id);
            }
            if known.key == VACANT {
                return Err(slot);
            }
            slot = (slot + 1) & (slots - 1);
        }
    }

    pub(super) fn lookup(&self, key: Key) -> Option<u16> {
        match self.probe(key) {
            Probe::Found(id) => Some(id),
            Probe::Vacant(_) => None,
            Probe::Far => self.probe_far(key).ok(),
        }
    }

    #[inline]
    pub(super) fn intern(&mut self, key: Key) -> u16 {
        let home = Self::home(key, NEAR_SLOTS);
        if self.near_keys[home] == key {
            return self.near_ids[home];
        }
        self.intern_slow(key)
    }

    #[cold]
    #[inline(never)]
    fn intern_slow(&mut self, key: Key) -> u16 {
        match self.probe(key) {
            Probe::Found(id) => id,
            Probe::Vacant(slot) => self.insert(key, slot),
            Probe::Far => self.intern_far(key),
        }
    }

    // The key's id from the far table, which the key's near home then
    // keeps.
    #[inline(never)]
    fn intern_far(&mut self, key: Key) -> u16 {
        let id = match self.probe_far(key) {
            Ok(id) => id,
            Err(slot) => self.insert(key, slot),
        };
        if id != NODE_SOURCE_SPILL_ID {
            let home = Self::home(key, NEAR_SLOTS);
            self.near_keys[home] = key;
            self.near_ids[home] = id;
        }
        id
    }

    #[cold]
    #[inline(never)]
    fn insert(&mut self, key: Key, slot: usize) -> u16 {
        if self.is_full() {
            return NODE_SOURCE_SPILL_ID;
        }
        let id = self.push_key(key);
        if !self.far.is_empty() && 2 * self.len() <= self.far.len() {
            self.far[slot] = FarSlot { key, id };
        } else if self.far.is_empty() && self.len() <= NEAR_KEYS {
            self.near_keys[slot] = key;
            self.near_ids[slot] = id;
        } else {
            self.rebuild_far();
            self.near_keys = [VACANT; NEAR_SLOTS];
            self.near_ids = [NODE_SOURCE_ROOT_ID; NEAR_SLOTS];
        }
        id
    }

    // Puts every key into a far table of twice as many slots as keys,
    // rounded up to a power of two.
    fn rebuild_far(&mut self) {
        let slots = (2 * self.len()).next_power_of_two();
        if self.far.capacity() < slots {
            self.far = Vec::with_capacity(slots);
        }
        self.far.clear();
        self.far.resize(slots, FarSlot::VACANT);
        let inline_len = usize::from(self.inline_len);
        let keys = self.inline_keys[..inline_len]
            .iter()
            .chain(&self.overflow_keys);
        for (&key, id) in keys.zip(1..) {
            let mut slot = Self::home(key, slots);
            while self.far[slot].key != VACANT {
                slot = (slot + 1) & (slots - 1);
            }
            self.far[slot] = FarSlot { key, id };
        }
    }

    #[inline]
    pub(super) fn resolve(&self, id: u16) -> Key {
        if id == NODE_SOURCE_ROOT_ID {
            return BRANCH_PATH_ROOT;
        }
        let idx = usize::from(id - 1);
        let inline_len = usize::from(self.inline_len);
        if idx < inline_len {
            self.inline_keys[idx]
        } else {
            self.overflow_keys
                .get(idx - inline_len)
                .copied()
                .unwrap_or(BRANCH_PATH_ROOT)
        }
    }

    pub(super) fn clear(&mut self) {
        self.id = NEXT_NODE_SOURCE_INTERNER_ID.fetch_add(1, Ordering::Relaxed);
        self.inline_len = 0;
        self.overflow_keys.clear();
        self.near_keys = [VACANT; NEAR_SLOTS];
        self.near_ids = [NODE_SOURCE_ROOT_ID; NEAR_SLOTS];
        self.far.clear();
        self.snapshot = None;
    }

    pub(super) fn shrink_to_fit(&mut self) {
        self.overflow_keys.shrink_to_fit();
        self.far.shrink_to_fit();
        if self.len() == 0 {
            self.snapshot = None;
        }
    }
}
