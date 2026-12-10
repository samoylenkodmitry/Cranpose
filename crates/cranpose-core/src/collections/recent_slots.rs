//! The entries a pass looked up lately, in a few slots it picks itself.

// One slot for each bit of the set of filled slots.
const SLOTS: u32 = u64::BITS;

/// The entry put last in each of 64 slots, where the caller picks a key's
/// slot: a lookup compares one key, and [`clear`](Self::clear) empties only
/// the slots filled since the last clear.
pub struct RecentSlots<K, V> {
    slots: [Option<(K, V)>; SLOTS as usize],
    filled: u64,
}

impl<K: Copy + PartialEq, V: Copy> RecentSlots<K, V> {
    /// A table with every slot empty.
    pub const fn new() -> Self {
        Self {
            slots: [None; SLOTS as usize],
            filled: 0,
        }
    }

    /// The value put last under `key` in the slot `pick` names, counted
    /// modulo 64.
    #[inline]
    pub fn get(&self, pick: u32, key: &K) -> Option<V> {
        match &self.slots[(pick % SLOTS) as usize] {
            Some((held, value)) if held == key => Some(*value),
            _ => None,
        }
    }

    /// Puts `value` under `key` in the slot `pick` names, in place of the
    /// entry the slot held.
    #[inline]
    pub fn put(&mut self, pick: u32, key: K, value: V) {
        let slot = pick % SLOTS;
        self.slots[slot as usize] = Some((key, value));
        self.filled |= 1 << slot;
    }

    /// Empties the slots filled since the last clear.
    pub fn clear(&mut self) {
        let mut filled = std::mem::take(&mut self.filled);
        while filled != 0 {
            self.slots[filled.trailing_zeros() as usize] = None;
            filled &= filled - 1;
        }
    }
}

impl<K: Copy + PartialEq, V: Copy> Default for RecentSlots<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "tests/recent_slots_tests.rs"]
mod tests;
