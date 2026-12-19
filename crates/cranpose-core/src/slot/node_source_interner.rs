use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use super::types::BRANCH_PATH_ROOT;
use crate::Key;

const NODE_SOURCE_LINEAR_LIMIT: usize = 16;
pub(super) const NODE_SOURCE_ROOT_ID: u16 = 0;
pub(super) const NODE_SOURCE_SPILL_ID: u16 = u16::MAX;
const MAX_INTERNED_NODE_SOURCES: usize = (NODE_SOURCE_SPILL_ID - 1) as usize;

const NODE_SOURCE_CACHE_LEN: usize = 32;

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
    index: crate::collections::map::HashMap<u64, u64>,
    fast_keys: [Key; NODE_SOURCE_CACHE_LEN],
    fast_ids: [u16; NODE_SOURCE_CACHE_LEN],
    snapshot: Option<Arc<NodeSourceSnapshot>>,
}

impl Default for NodeSourceInterner {
    fn default() -> Self {
        Self {
            id: NEXT_NODE_SOURCE_INTERNER_ID.fetch_add(1, Ordering::Relaxed),
            inline_keys: [Key(0); INLINE_NODE_SOURCES_CAP],
            inline_len: 0,
            overflow_keys: Vec::new(),
            index: crate::collections::map::HashMap::default(),
            fast_keys: [Key(0); NODE_SOURCE_CACHE_LEN],
            fast_ids: [0; NODE_SOURCE_CACHE_LEN],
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

    fn find_linear(&self, key: Key) -> Option<u16> {
        let inline_len = usize::from(self.inline_len);
        if let Some(pos) = self.inline_keys[..inline_len]
            .iter()
            .position(|&known| known == key)
        {
            return Some(u16::try_from(pos + 1).expect("linear interner fits in u16"));
        }
        self.overflow_keys
            .iter()
            .position(|&known| known == key)
            .map(|pos| u16::try_from(inline_len + pos + 1).expect("linear interner fits in u16"))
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

    #[inline]
    fn fast_slot(key: Key) -> usize {
        let mixed = key.0.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        ((mixed >> 59) as usize) & (NODE_SOURCE_CACHE_LEN - 1)
    }

    #[inline]
    pub(super) fn is_full(&self) -> bool {
        self.len() >= MAX_INTERNED_NODE_SOURCES
    }

    #[inline]
    pub(super) fn lookup(&self, key: Key) -> Option<u16> {
        if key == BRANCH_PATH_ROOT {
            return Some(NODE_SOURCE_ROOT_ID);
        }
        let slot = Self::fast_slot(key);
        let cached = self.fast_ids[slot];
        if cached != 0 && self.fast_keys[slot] == key {
            return Some(cached);
        }
        if self.index.is_empty() {
            return self.find_linear(key);
        }
        self.index
            .get(&{ key.0 })
            .and_then(|&id| u16::try_from(id).ok())
    }

    #[inline]
    pub(super) fn intern(&mut self, key: Key) -> u16 {
        if key == BRANCH_PATH_ROOT {
            return NODE_SOURCE_ROOT_ID;
        }
        let slot = Self::fast_slot(key);
        let cached = self.fast_ids[slot];
        if cached != 0 && self.fast_keys[slot] == key {
            return cached;
        }
        self.intern_miss(key, slot)
    }

    #[cold]
    #[inline(never)]
    fn intern_miss(&mut self, key: Key, slot: usize) -> u16 {
        if self.index.is_empty() {
            if let Some(id) = self.find_linear(key) {
                self.fast_keys[slot] = key;
                self.fast_ids[slot] = id;
                return id;
            }
            if self.len() < NODE_SOURCE_LINEAR_LIMIT {
                let id = self.push_key(key);
                self.fast_keys[slot] = key;
                self.fast_ids[slot] = id;
                return id;
            }
            self.index.reserve(self.len() + 1);
            let inline_len = usize::from(self.inline_len);
            for (pos, &known) in self.inline_keys[..inline_len].iter().enumerate() {
                self.index.insert(known.0, (pos + 1) as u64);
            }
            for (pos, &known) in self.overflow_keys.iter().enumerate() {
                self.index.insert(known.0, (inline_len + pos + 1) as u64);
            }
        }
        if let Some(&id) = self.index.get(&{ key.0 }) {
            let id = u16::try_from(id).expect("interned id fits in u16");
            self.fast_keys[slot] = key;
            self.fast_ids[slot] = id;
            return id;
        }
        if self.len() >= MAX_INTERNED_NODE_SOURCES {
            return NODE_SOURCE_SPILL_ID;
        }
        let id = self.push_key(key);
        self.index.insert(key.0, u64::from(id));
        self.fast_keys[slot] = key;
        self.fast_ids[slot] = id;
        id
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
        self.index.clear();
        self.fast_ids = [0; NODE_SOURCE_CACHE_LEN];
        self.snapshot = None;
    }

    pub(super) fn shrink_to_fit(&mut self) {
        self.overflow_keys.shrink_to_fit();
        self.index.shrink_to_fit();
        if self.len() == 0 {
            self.snapshot = None;
        }
    }
}
