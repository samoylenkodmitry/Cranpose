use crate::collections::map::HashMap;

const SMALL_U64_MAP_CAP: usize = 4;

#[derive(Clone, Default)]
enum SmallU64Storage {
    #[default]
    Empty,
    Inline {
        len: u8,
        entries: [(u64, u64); SMALL_U64_MAP_CAP],
    },
    Map(Box<HashMap<u64, u64>>),
}

// Inline-first 64-bit associative map shared by `ExplicitKeyMap` and
// `MovableIndex`, avoiding both per-table heap maps for small tables and
// duplicate `HashMap` monomorphizations.
#[derive(Clone, Default)]
pub(in crate::slot) struct SmallU64Map(SmallU64Storage);

impl SmallU64Map {
    #[inline(never)]
    pub(in crate::slot) fn insert(&mut self, key: u64, value: u64) {
        match &mut self.0 {
            SmallU64Storage::Empty => {
                let mut entries = [(0, 0); SMALL_U64_MAP_CAP];
                entries[0] = (key, value);
                self.0 = SmallU64Storage::Inline { len: 1, entries };
            }
            SmallU64Storage::Inline { len, entries } => {
                let count = usize::from(*len);
                for (existing_key, existing_val) in &mut entries[..count] {
                    if *existing_key == key {
                        *existing_val = value;
                        return;
                    }
                }
                if count < SMALL_U64_MAP_CAP {
                    entries[count] = (key, value);
                    *len += 1;
                    return;
                }
                self.spill_to_map(key, value);
            }
            SmallU64Storage::Map(map) => {
                map.insert(key, value);
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn spill_to_map(&mut self, key: u64, value: u64) {
        let SmallU64Storage::Inline { len, entries } = &self.0 else {
            return;
        };
        let count = usize::from(*len);
        let mut map = HashMap::with_capacity_and_hasher(count + 1, Default::default());
        for &(existing_key, existing_val) in &entries[..count] {
            map.insert(existing_key, existing_val);
        }
        map.insert(key, value);
        self.0 = SmallU64Storage::Map(Box::new(map));
    }

    #[inline(never)]
    pub(in crate::slot) fn remove(&mut self, key: u64) -> Option<u64> {
        match &mut self.0 {
            SmallU64Storage::Empty => None,
            SmallU64Storage::Inline { len, entries } => {
                let count = usize::from(*len);
                let pos = entries[..count].iter().position(|(k, _)| *k == key)?;
                let removed = entries[pos].1;
                let last = count - 1;
                entries[pos] = entries[last];
                if last == 0 {
                    self.0 = SmallU64Storage::Empty;
                } else {
                    *len -= 1;
                }
                Some(removed)
            }
            SmallU64Storage::Map(map) => map.remove(&key),
        }
    }

    #[inline(never)]
    pub(in crate::slot) fn remove_if_eq(&mut self, key: u64, expected: u64) {
        match &mut self.0 {
            SmallU64Storage::Empty => {}
            SmallU64Storage::Inline { len, entries } => {
                let count = usize::from(*len);
                if let Some(pos) = entries[..count]
                    .iter()
                    .position(|&(k, v)| k == key && v == expected)
                {
                    let last = count - 1;
                    entries[pos] = entries[last];
                    if last == 0 {
                        self.0 = SmallU64Storage::Empty;
                    } else {
                        *len -= 1;
                    }
                }
            }
            SmallU64Storage::Map(map) => {
                if map.get(&key) == Some(&expected) {
                    map.remove(&key);
                }
            }
        }
    }

    #[inline(never)]
    pub(in crate::slot) fn get(&self, key: u64) -> Option<u64> {
        match &self.0 {
            SmallU64Storage::Empty => None,
            SmallU64Storage::Inline { len, entries } => entries[..usize::from(*len)]
                .iter()
                .find_map(|&(k, v)| (k == key).then_some(v)),
            SmallU64Storage::Map(map) => map.get(&key).copied(),
        }
    }

    #[inline(never)]
    pub(in crate::slot) fn clear(&mut self) {
        match &mut self.0 {
            SmallU64Storage::Empty => {}
            SmallU64Storage::Inline { .. } => self.0 = SmallU64Storage::Empty,
            SmallU64Storage::Map(map) => map.clear(),
        }
    }

    #[inline(never)]
    pub(in crate::slot) fn shrink_to_fit(&mut self) {
        if let SmallU64Storage::Map(map) = &mut self.0 {
            if map.is_empty() {
                self.0 = SmallU64Storage::Empty;
            } else {
                map.shrink_to_fit();
            }
        }
    }
}
