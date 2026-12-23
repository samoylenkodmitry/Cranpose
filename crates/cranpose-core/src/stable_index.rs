//! Where each stable node id's node lives in the applier's typed slabs, and
//! how many times that id's storage was recycled.
//!
//! Sequential low ids sit in one flat array so a lookup is a single bounds
//! check and load; sparse or far ids spill into [`IdPages`] whose pages free
//! once none of their ids holds a live slot or a retired generation.

use std::mem::size_of;

use crate::{
    NodeId, RecycleOrigin,
    collections::id_pages::{IdPages, PAGE_LEN, Vacant},
    memory_applier::DenseSlot,
};

// Bit 31 of `meta`: node is virtual (subcompose slot wrapper).
const VIRTUAL: u32 = 1 << 31;
// Bit 30 of `meta`: node came from a warm recycled shell.
const WARM_ORIGIN: u32 = 1 << 30;
// Low 30 bits of `meta`: recycle generation counter.
const GEN_MASK: u32 = (1 << 30) - 1;

const INITIAL_LOW_CAP: usize = 32;
const LARGE_LOW_GROWTH_THRESHOLD: usize = 32 * 1024;
const LARGE_LOW_GROWTH_DIVISOR: usize = 4;
const MAX_LOW_LEN: usize = 524_288;

#[derive(Clone, Copy)]
struct Entry {
    slot: DenseSlot,
    meta: u32,
}

const _: () = assert!(size_of::<Entry>() == 8, "StableIndex Entry stays 8 B");

impl Entry {
    const EMPTY: Self = Self {
        slot: DenseSlot::EMPTY,
        meta: 0,
    };

    #[inline]
    const fn has_slot(self) -> bool {
        self.slot.is_live() || self.slot.is_lent()
    }

    #[inline]
    const fn generation(self) -> u32 {
        self.meta & GEN_MASK
    }

    #[inline]
    const fn is_virtual(self) -> bool {
        self.meta & VIRTUAL != 0
    }

    #[inline]
    const fn origin(self) -> RecycleOrigin {
        if self.meta & WARM_ORIGIN != 0 {
            RecycleOrigin::Warm
        } else {
            RecycleOrigin::Cold
        }
    }

    #[inline]
    fn set_origin(&mut self, origin: RecycleOrigin) {
        match origin {
            RecycleOrigin::Warm => self.meta |= WARM_ORIGIN,
            RecycleOrigin::Cold => self.meta &= !WARM_ORIGIN,
        }
    }
}

impl Vacant for Entry {
    fn vacant() -> Self {
        Self::EMPTY
    }

    fn is_vacant(&self) -> bool {
        self.slot.is_empty() && self.generation() == 0
    }
}

pub(crate) struct StableIndex {
    low: Vec<Entry>,
    far: IdPages<Entry>,
    low_occupied: usize,
    low_cap_limit: usize,
    live: usize,
}

impl Default for StableIndex {
    fn default() -> Self {
        Self {
            low: Vec::new(),
            far: IdPages::default(),
            low_occupied: 0,
            low_cap_limit: MAX_LOW_LEN,
            live: 0,
        }
    }
}

impl StableIndex {
    fn next_low_cap(old_len: usize, needed: usize) -> usize {
        let mut cap = if old_len < INITIAL_LOW_CAP {
            INITIAL_LOW_CAP
        } else if old_len < LARGE_LOW_GROWTH_THRESHOLD {
            old_len.saturating_mul(2)
        } else {
            old_len.saturating_add((old_len / LARGE_LOW_GROWTH_DIVISOR).max(INITIAL_LOW_CAP))
        };
        if cap < needed {
            cap = needed;
        }
        cap.min(MAX_LOW_LEN)
    }

    #[inline]
    pub(crate) fn low_len(&self) -> usize {
        self.low.len()
    }

    #[inline]
    pub(crate) fn low_capacity(&self) -> usize {
        self.low.capacity()
    }

    #[inline]
    pub(crate) fn low_slot(&self, id: NodeId) -> Option<DenseSlot> {
        self.low.get(id.0).map(|entry| entry.slot)
    }

    #[inline]
    pub(crate) fn low_slot_and_generation(&self, id: NodeId) -> Option<(DenseSlot, u32)> {
        let entry = *self.low.get(id.0)?;
        Some((entry.slot, entry.generation()))
    }

    #[inline]
    pub(crate) fn low_slot_and_virtual(&self, id: NodeId) -> Option<(DenseSlot, bool)> {
        let entry = *self.low.get(id.0)?;
        entry
            .slot
            .is_live()
            .then_some((entry.slot, entry.is_virtual()))
    }

    #[inline]
    pub(crate) fn low_live_generation(&self, id: NodeId) -> Option<u32> {
        let entry = *self.low.get(id.0)?;
        entry.slot.is_live().then_some(entry.generation())
    }

    #[inline]
    fn entry(&self, id: NodeId) -> Entry {
        if let Some(&entry) = self.low.get(id.0) {
            return entry;
        }
        self.far_entry(id)
    }

    #[cold]
    #[inline(never)]
    fn far_entry(&self, id: NodeId) -> Entry {
        self.far.entry(id.0).copied().unwrap_or(Entry::EMPTY)
    }

    #[inline]
    pub(crate) fn slot(&self, id: NodeId) -> Option<DenseSlot> {
        let slot = self.entry(id).slot;
        slot.is_live().then_some(slot)
    }

    #[inline]
    pub(crate) fn slot_and_virtual(&self, id: NodeId) -> Option<(DenseSlot, bool)> {
        let entry = self.entry(id);
        entry
            .slot
            .is_live()
            .then_some((entry.slot, entry.is_virtual()))
    }

    #[inline]
    pub(crate) fn slot_and_generation(&self, id: NodeId) -> Option<(DenseSlot, u32)> {
        let entry = self.entry(id);
        entry
            .slot
            .is_live()
            .then_some((entry.slot, entry.generation()))
    }

    #[inline]
    pub(crate) fn generation(&self, id: NodeId) -> u32 {
        self.entry(id).generation()
    }

    #[inline]
    pub(crate) fn is_live_in_low(&self, id: NodeId) -> bool {
        self.low.get(id.0).is_some_and(|entry| entry.slot.is_live())
    }

    pub(crate) fn set_slot(&mut self, id: NodeId, slot: DenseSlot, origin: RecycleOrigin) -> u32 {
        debug_assert!(slot.is_live(), "set_slot requires a live DenseSlot");
        let mut generation = 0;
        self.update(id, |entry| {
            entry.slot = slot;
            entry.meta &= GEN_MASK;
            entry.set_origin(origin);
            generation = entry.generation();
        });
        generation
    }

    #[inline]
    pub(crate) fn insert_fresh(&mut self, id: NodeId, slot: DenseSlot) {
        debug_assert!(slot.is_live(), "insert_fresh requires a live DenseSlot");
        if id.0 < self.low.len() {
            let entry = &mut self.low[id.0];
            let was_vacant = entry.is_vacant();
            let had_live = entry.slot.is_live();
            *entry = Entry { slot, meta: 0 };
            if was_vacant {
                self.low_occupied += 1;
            }
            if !had_live {
                self.live += 1;
            }
            return;
        }
        self.insert_fresh_grow(id, slot);
    }

    #[cold]
    #[inline(never)]
    fn insert_fresh_grow(&mut self, id: NodeId, slot: DenseSlot) {
        self.update(id, |entry| {
            entry.slot = slot;
            entry.meta = 0;
        });
    }

    pub(crate) fn mark_virtual(&mut self, id: NodeId) {
        self.update(id, |entry| {
            debug_assert!(entry.has_slot(), "only a stored node is virtual");
            entry.meta |= VIRTUAL;
        });
    }

    pub(crate) fn set_origin(&mut self, id: NodeId, origin: RecycleOrigin) -> bool {
        let mut updated = false;
        if let Some(entry) = self.low.get_mut(id.0) {
            if entry.slot.is_live() {
                entry.set_origin(origin);
                updated = true;
            }
            return updated;
        }
        if let Some(entry) = self.far.entry_mut(id.0)
            && entry.slot.is_live()
        {
            entry.set_origin(origin);
            updated = true;
        }
        updated
    }

    // Temporarily marks a live node as lent without advancing its generation.
    pub(crate) fn take_for_lend(&mut self, id: NodeId) -> Option<DenseSlot> {
        if let Some(entry) = self.low.get_mut(id.0) {
            let slot = entry.slot;
            if !slot.is_live() {
                return None;
            }
            entry.slot = DenseSlot::LENT;
            self.live -= 1;
            return Some(slot);
        }
        let entry = self.far.entry_mut(id.0)?;
        let slot = entry.slot;
        if !slot.is_live() {
            return None;
        }
        entry.slot = DenseSlot::LENT;
        self.live -= 1;
        Some(slot)
    }

    // Restores a lent node if its slot was not replaced while lent.
    pub(crate) fn restore_lent(&mut self, id: NodeId, slot: DenseSlot) -> bool {
        if let Some(entry) = self.low.get_mut(id.0) {
            if entry.slot.is_lent() {
                entry.slot = slot;
                self.live += 1;
                return true;
            }
            return false;
        }
        if let Some(entry) = self.far.entry_mut(id.0)
            && entry.slot.is_lent()
        {
            entry.slot = slot;
            self.live += 1;
            return true;
        }
        false
    }

    // Removes a live node, returning its slot and origin while advancing its
    // generation.
    pub(crate) fn release(&mut self, id: NodeId) -> Option<(DenseSlot, RecycleOrigin)> {
        let mut removed = None;
        self.update(id, |entry| {
            let slot = entry.slot;
            let origin = entry.origin();
            if slot.is_live() {
                removed = Some((slot, origin));
            }
            entry.slot = DenseSlot::EMPTY;
            entry.meta = entry.generation().wrapping_add(1) & GEN_MASK;
        });
        removed
    }

    pub(crate) fn retain_retired(&mut self, keep: impl Fn(NodeId) -> bool) {
        for (index, entry) in self.low.iter_mut().enumerate() {
            if entry.is_vacant() || entry.has_slot() || keep(NodeId(index)) {
                continue;
            }
            *entry = Entry::EMPTY;
            self.low_occupied -= 1;
        }
        while self.low.last().is_some_and(Vacant::is_vacant) {
            self.low.pop();
        }
        self.far
            .retain(|id, entry| entry.has_slot() || keep(NodeId(id)));

        let should_spill = !self.low.is_empty()
            && (self.low_occupied == 0
                || (self.low.len() >= PAGE_LEN
                    && self.low[..PAGE_LEN].iter().all(Vacant::is_vacant))
                || (self.low.len() >= 512 && self.low_occupied * 4 < self.low.len()));
        if should_spill {
            for (index, entry) in self.low.drain(..).enumerate() {
                if !entry.is_vacant() {
                    self.far.insert_held(index, entry);
                }
            }
            self.low.shrink_to_fit();
            self.low_occupied = 0;
            self.low_cap_limit = 0;
        } else if self.low.is_empty() {
            self.low.shrink_to_fit();
        }

        if self.low_occupied == 0 && self.far.occupied() == 0 {
            self.low = Vec::new();
            self.low_cap_limit = MAX_LOW_LEN;
        }
    }

    pub(crate) fn for_each_live_slot(&self, mut visit: impl FnMut(DenseSlot, RecycleOrigin)) {
        for entry in &self.low {
            if entry.slot.is_live() {
                visit(entry.slot, entry.origin());
            }
        }
        self.far.for_each_held(|_, entry| {
            if entry.slot.is_live() {
                visit(entry.slot, entry.origin());
            }
        });
    }

    pub(crate) fn for_each_live_slot_mut(&mut self, mut visit: impl FnMut(&mut DenseSlot)) {
        for entry in &mut self.low {
            if entry.slot.is_live() {
                visit(&mut entry.slot);
            }
        }
        self.far.for_each_held_mut(|_, entry| {
            if entry.slot.is_live() {
                visit(&mut entry.slot);
            }
        });
    }

    pub(crate) fn live(&self) -> usize {
        self.live
    }

    pub(crate) fn occupied(&self) -> usize {
        self.low_occupied + self.far.occupied()
    }

    pub(crate) fn capacity(&self) -> usize {
        self.low.capacity() + self.far.capacity()
    }

    fn update(&mut self, id: NodeId, change: impl FnOnce(&mut Entry)) {
        if id.0 < self.low.len() {
            self.update_low_entry(id.0, change);
            return;
        }
        if id.0 < self.low_cap_limit && id.0 < self.low.len().saturating_add(PAGE_LEN) {
            let needed = id.0 + 1;
            if needed > self.low.capacity() {
                let target = Self::next_low_cap(self.low.len(), needed);
                self.low
                    .reserve_exact(target.saturating_sub(self.low.len()));
            }
            self.low.resize(needed, Entry::EMPTY);
            self.update_low_entry(id.0, change);
            return;
        }
        self.low_cap_limit = self.low_cap_limit.min(id.0);
        let mut had_live = false;
        let mut has_live = false;
        self.far.update(id.0, |entry| {
            had_live = entry.slot.is_live();
            change(entry);
            has_live = entry.slot.is_live();
        });
        self.live = self.live + usize::from(has_live) - usize::from(had_live);
    }

    fn update_low_entry(&mut self, index: usize, change: impl FnOnce(&mut Entry)) {
        let entry = &mut self.low[index];
        let held_before = usize::from(!entry.is_vacant());
        let had_live = entry.slot.is_live();
        change(entry);
        let held_after = usize::from(!entry.is_vacant());
        let has_live = entry.slot.is_live();
        self.low_occupied = self.low_occupied + held_after - held_before;
        self.live = self.live + usize::from(has_live) - usize::from(had_live);
    }
}

#[cfg(test)]
#[path = "tests/stable_index_tests.rs"]
mod tests;
