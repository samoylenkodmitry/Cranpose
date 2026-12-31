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
    memory_applier::{DenseSlot, NodeVirtuality},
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
const WINDOW_CLUSTER_GAP: usize = PAGE_LEN * 2;
const FAR_PROMOTE_MIN: usize = 32;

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

    #[inline]
    fn take_slot(
        &mut self,
        slot: DenseSlot,
        origin: RecycleOrigin,
        virtuality: NodeVirtuality,
    ) -> u32 {
        let generation = self.generation();
        self.slot = slot;
        self.meta = generation
            | if virtuality == NodeVirtuality::Virtual {
                VIRTUAL
            } else {
                0
            }
            | if origin == RecycleOrigin::Warm {
                WARM_ORIGIN
            } else {
                0
            };
        generation
    }

    #[inline]
    fn try_reuse(
        &mut self,
        id: NodeId,
        next_stable_id: NodeId,
        slot: DenseSlot,
        origin: RecycleOrigin,
        virtuality: NodeVirtuality,
    ) -> Result<u32, SlotReuseError> {
        if self.has_slot() {
            return Err(SlotReuseError::Reserved);
        }
        let generation = self.generation();
        if id < next_stable_id && (generation == 0 || generation >= GEN_MASK) {
            return Err(SlotReuseError::Expired);
        }
        Ok(self.take_slot(slot, origin, virtuality))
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
    low_base: usize,
    far: IdPages<Entry>,
    low_occupied: usize,
    low_cap_limit: usize,
    far_promote_at: usize,
    live: usize,
}

impl Default for StableIndex {
    fn default() -> Self {
        Self {
            low: Vec::new(),
            low_base: 0,
            far: IdPages::default(),
            low_occupied: 0,
            low_cap_limit: MAX_LOW_LEN,
            far_promote_at: FAR_PROMOTE_MIN,
            live: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowRebase {
    Allowed,
    Deferred,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlotReuseError {
    Reserved,
    Expired,
}

#[derive(Clone, Copy)]
struct WindowCluster {
    start: usize,
    end: usize,
    live: usize,
    occupied: usize,
}

impl WindowCluster {
    fn is_dense(self) -> bool {
        let span = self.end - self.start + 1;
        span <= MAX_LOW_LEN && (span < 512 || self.occupied * 4 >= span)
    }

    fn beats(self, other: Self) -> bool {
        (self.live, self.occupied, self.start) > (other.live, other.occupied, other.start)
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
        self.low
            .get(id.0.wrapping_sub(self.low_base))
            .map(|entry| entry.slot)
    }

    #[inline]
    pub(crate) fn low_slot_and_index(&self, id: NodeId) -> Option<(DenseSlot, usize)> {
        let index = id.0.wrapping_sub(self.low_base);
        self.low.get(index).map(|entry| (entry.slot, index))
    }

    #[inline]
    pub(crate) fn low_live_index(&self, id: NodeId) -> Option<usize> {
        let index = id.0.wrapping_sub(self.low_base);
        self.low
            .get(index)
            .is_some_and(|entry| entry.slot.is_live())
            .then_some(index)
    }

    #[inline]
    pub(crate) fn low_slot_and_generation(&self, id: NodeId) -> Option<(DenseSlot, u32)> {
        let entry = *self.low.get(id.0.wrapping_sub(self.low_base))?;
        Some((entry.slot, entry.generation()))
    }

    #[inline]
    pub(crate) fn low_slot_and_virtual(&self, id: NodeId) -> Option<(DenseSlot, usize, bool)> {
        let index = id.0.wrapping_sub(self.low_base);
        let entry = *self.low.get(index)?;
        entry
            .slot
            .is_live()
            .then_some((entry.slot, index, entry.is_virtual()))
    }

    #[inline]
    pub(crate) fn low_live_generation(&self, id: NodeId) -> Option<u32> {
        let entry = *self.low.get(id.0.wrapping_sub(self.low_base))?;
        entry.slot.is_live().then_some(entry.generation())
    }

    #[inline]
    fn entry(&self, id: NodeId) -> Entry {
        if let Some(&entry) = self.low.get(id.0.wrapping_sub(self.low_base)) {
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
    pub(crate) fn is_reserved(&self, id: NodeId) -> bool {
        self.entry(id).has_slot()
    }

    #[inline]
    pub(crate) fn is_lent(&self, id: NodeId) -> bool {
        self.entry(id).slot.is_lent()
    }

    #[inline]
    pub(crate) fn can_reuse_retired(&self, id: NodeId) -> bool {
        let entry = self.entry(id);
        let generation = entry.generation();
        entry.slot.is_empty() && generation > 0 && generation < GEN_MASK
    }

    pub(crate) fn reserve_retired_generation(&mut self, id: NodeId) {
        self.update(id, |entry| {
            debug_assert!(
                entry.slot.is_empty(),
                "warm recycled id must not overwrite a live or lent slot"
            );
            if entry.generation() == 0 {
                entry.meta = 1;
            }
        });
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

    // Reuses `id` for `slot` in one lookup when `id` is empty and either
    // never-allocated (`id >= next_stable_id`) or retired (`0 < gen < GEN_MASK`).
    #[inline]
    pub(crate) fn try_reuse_slot(
        &mut self,
        id: NodeId,
        next_stable_id: NodeId,
        slot: DenseSlot,
        origin: RecycleOrigin,
        virtuality: NodeVirtuality,
    ) -> Result<u32, SlotReuseError> {
        debug_assert!(slot.is_live(), "try_reuse_slot requires a live DenseSlot");
        let rel = id.0.wrapping_sub(self.low_base);
        if let Some(entry) = self.low.get_mut(rel) {
            let was_vacant = entry.is_vacant();
            let generation = entry.try_reuse(id, next_stable_id, slot, origin, virtuality)?;
            if was_vacant {
                self.low_occupied += 1;
            }
            self.live += 1;
            return Ok(generation);
        }
        self.try_reuse_slot_slow(id, next_stable_id, slot, origin, virtuality)
    }

    #[cold]
    #[inline(never)]
    fn try_reuse_slot_slow(
        &mut self,
        id: NodeId,
        next_stable_id: NodeId,
        slot: DenseSlot,
        origin: RecycleOrigin,
        virtuality: NodeVirtuality,
    ) -> Result<u32, SlotReuseError> {
        let mut check = self.entry(id);
        check.try_reuse(id, next_stable_id, slot, origin, virtuality)?;
        let mut out = 0;
        self.update(id, |entry| {
            out = entry.take_slot(slot, origin, virtuality);
        });
        Ok(out)
    }

    pub(crate) fn set_slot(
        &mut self,
        id: NodeId,
        slot: DenseSlot,
        origin: RecycleOrigin,
        virtuality: NodeVirtuality,
    ) -> u32 {
        debug_assert!(slot.is_live(), "set_slot requires a live DenseSlot");
        let mut generation = 0;
        self.update(id, |entry| {
            generation = entry.take_slot(slot, origin, virtuality);
        });
        generation
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn insert_fresh(&mut self, id: NodeId, slot: DenseSlot) {
        debug_assert!(slot.is_live(), "insert_fresh requires a live DenseSlot");
        let len = self.low.len();
        if id.0 == self.low_base.wrapping_add(len)
            && len < self.low.capacity()
            && id.0 < self.low_cap_limit
        {
            self.low.push(Entry { slot, meta: 0 });
            self.low_occupied += 1;
            self.live += 1;
            return;
        }
        self.insert_fresh_slow(id, slot);
    }

    #[cold]
    #[inline(never)]
    fn insert_fresh_slow(&mut self, id: NodeId, slot: DenseSlot) {
        if let Some(rel) = id.0.checked_sub(self.low_base)
            && rel < self.low.len()
        {
            let entry = &mut self.low[rel];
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
        if let Some(entry) = self.low.get_mut(id.0.wrapping_sub(self.low_base)) {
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
        if let Some(entry) = self.low.get_mut(id.0.wrapping_sub(self.low_base)) {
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
        if let Some(entry) = self.low.get_mut(id.0.wrapping_sub(self.low_base)) {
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

    pub(crate) fn release_all_lent(&mut self) {
        let release = |entry: &mut Entry| {
            if entry.slot.is_lent() {
                entry.slot = DenseSlot::EMPTY;
                entry.meta = (entry.generation() + 1).min(GEN_MASK);
            }
        };
        for entry in &mut self.low {
            release(entry);
        }
        self.far.for_each_held_mut(|_, entry| release(entry));
    }

    // Removes a live node, returning its slot and origin while advancing its
    // generation. Saturates at `GEN_MASK` so an exhausted id never wraps to 0.
    pub(crate) fn release(&mut self, id: NodeId) -> Option<(DenseSlot, RecycleOrigin)> {
        let mut removed = None;
        self.update(id, |entry| {
            let slot = entry.slot;
            if slot.is_live() {
                removed = Some((slot, entry.origin()));
            } else if slot.is_lent() {
                return;
            }
            entry.slot = DenseSlot::EMPTY;
            entry.meta = (entry.generation() + 1).min(GEN_MASK);
        });
        removed
    }

    #[inline]
    pub(crate) fn far_dominates(&self) -> bool {
        self.far.occupied() >= self.far_promote_at && self.far.occupied() > self.low_occupied
    }

    pub(crate) fn needs_window_recenter(&self) -> bool {
        let low_sparse = !self.low.is_empty()
            && (self.low_occupied == 0
                || (self.low.len() >= PAGE_LEN
                    && self.low[..PAGE_LEN].iter().all(Vacant::is_vacant))
                || (self.low.len() >= 512 && self.low_occupied * 4 < self.low.len()));
        low_sparse || self.far_dominates()
    }

    #[cfg(test)]
    pub(crate) fn retain_retired(&mut self, keep: impl Fn(NodeId) -> bool) {
        let _: bool = self.retain_retired_with_window(keep, WindowRebase::Allowed);
    }

    pub(crate) fn retain_retired_with_window(
        &mut self,
        keep: impl Fn(NodeId) -> bool,
        rebase: WindowRebase,
    ) -> bool {
        let base = self.low_base;
        let occupied_before = self.occupied();
        for (index, entry) in self.low.iter_mut().enumerate() {
            if entry.is_vacant() || entry.has_slot() || keep(NodeId(base + index)) {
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
        if self.occupied() < occupied_before {
            self.far_promote_at = FAR_PROMOTE_MIN;
        }

        if self.low_occupied == 0 && self.far.occupied() == 0 {
            let rebased = self.low_base != 0;
            self.low = Vec::new();
            self.low_base = 0;
            self.low_cap_limit = MAX_LOW_LEN;
            self.far_promote_at = FAR_PROMOTE_MIN;
            return rebased;
        }

        if rebase == WindowRebase::Allowed && self.needs_window_recenter() {
            return self.recenter_low_window();
        }
        if self.low.is_empty() {
            self.low.shrink_to_fit();
        }
        false
    }

    // Moves outliers out of `low` into `far` and slides the `low` window over
    // the densest live id cluster so sequential ids stay on the flat fast path
    // across arbitrary page churn while roots remain live at old ids.
    #[cold]
    #[inline(never)]
    pub(crate) fn recenter_low_window(&mut self) -> bool {
        let Some((best, max_id)) = self.best_window_cluster() else {
            return false;
        };
        let old_base = self.low_base;
        if !best.is_dense() {
            let drained_any = !self.low.is_empty();
            for (index, entry) in self.low.drain(..).enumerate() {
                if !entry.is_vacant() {
                    self.far.insert_held(old_base + index, entry);
                }
            }
            self.low.shrink_to_fit();
            let next_base = max_id.saturating_add(1);
            self.low_base = next_base;
            self.low_occupied = 0;
            self.low_cap_limit = next_base.saturating_add(MAX_LOW_LEN);
            self.far_promote_at = self.far.occupied().saturating_mul(2).max(FAR_PROMOTE_MIN);
            return drained_any || self.low_base != old_base;
        }

        let new_base = best.start;
        let new_end = best.end;
        let new_len = new_end - new_base + 1;
        if new_base == old_base && new_len == self.low.len() {
            self.far_promote_at = self.far.occupied().saturating_mul(2).max(FAR_PROMOTE_MIN);
            return false;
        }
        let mut new_low = vec![Entry::EMPTY; new_len];
        let mut new_occupied = 0usize;

        for (index, entry) in self.low.drain(..).enumerate() {
            if entry.is_vacant() {
                continue;
            }
            let abs_id = old_base + index;
            if abs_id >= new_base && abs_id <= new_end {
                new_low[abs_id - new_base] = entry;
                new_occupied += 1;
            } else {
                self.far.insert_held(abs_id, entry);
            }
        }
        let mut next_far_above = usize::MAX;
        self.far.retain(|id, entry| {
            if id >= new_base && id <= new_end {
                new_low[id - new_base] = *entry;
                new_occupied += 1;
                false
            } else {
                if id > new_end && id < next_far_above {
                    next_far_above = id;
                }
                true
            }
        });
        self.low = new_low;
        self.low_base = new_base;
        self.low_occupied = new_occupied;
        self.low_cap_limit = next_far_above.min(new_base.saturating_add(MAX_LOW_LEN));
        self.far_promote_at = if self.far.occupied() > self.low_occupied {
            self.far.occupied().saturating_mul(2).max(FAR_PROMOTE_MIN)
        } else {
            FAR_PROMOTE_MIN
        };
        true
    }

    fn best_window_cluster(&self) -> Option<(WindowCluster, usize)> {
        let mut current: Option<WindowCluster> = None;
        let mut best: Option<WindowCluster> = None;
        let mut max_id = 0usize;
        let mut visit = |id: usize, is_live: bool| {
            max_id = max_id.max(id);
            let live = usize::from(is_live);
            match &mut current {
                Some(cluster)
                    if id.saturating_sub(cluster.end) <= WINDOW_CLUSTER_GAP
                        && id.saturating_sub(cluster.start) < MAX_LOW_LEN =>
                {
                    cluster.end = id;
                    cluster.live += live;
                    cluster.occupied += 1;
                }
                slot => {
                    if let Some(finished) = *slot
                        && best.is_none_or(|prev| finished.beats(prev))
                    {
                        best = Some(finished);
                    }
                    *slot = Some(WindowCluster {
                        start: id,
                        end: id,
                        live,
                        occupied: 1,
                    });
                }
            }
        };

        let low_base = self.low_base;
        let low_end = low_base.saturating_add(self.low.len());
        self.far.for_each_held(|id, entry| {
            if id < low_base {
                visit(id, entry.slot.is_live());
            }
        });
        for (index, entry) in self.low.iter().enumerate() {
            if !entry.is_vacant() {
                visit(low_base + index, entry.slot.is_live());
            }
        }
        self.far.for_each_held(|id, entry| {
            if id >= low_end {
                visit(id, entry.slot.is_live());
            }
        });
        if let Some(finished) = current
            && best.is_none_or(|prev| finished.beats(prev))
        {
            best = Some(finished);
        }
        best.map(|cluster| (cluster, max_id))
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

    #[inline]
    fn update(&mut self, id: NodeId, change: impl FnOnce(&mut Entry)) {
        let mut change = Some(change);
        self.update_entry(id, &mut |entry| {
            if let Some(change) = change.take() {
                change(entry);
            }
        });
    }

    #[inline(never)]
    fn update_entry(&mut self, id: NodeId, change: &mut dyn FnMut(&mut Entry)) {
        if let Some(rel) = id.0.checked_sub(self.low_base) {
            if rel < self.low.len() {
                self.update_low_entry(rel, change);
                return;
            }
            if id.0 < self.low_cap_limit && rel < self.low.len().saturating_add(PAGE_LEN) {
                let needed = rel + 1;
                if needed > self.low.capacity() {
                    let target = Self::next_low_cap(self.low.len(), needed);
                    self.low
                        .reserve_exact(target.saturating_sub(self.low.len()));
                }
                self.low.resize(needed, Entry::EMPTY);
                self.update_low_entry(rel, change);
                return;
            }
            self.low_cap_limit = self.low_cap_limit.min(id.0);
        }
        let mut had_live = false;
        let mut has_live = false;
        self.far.update(id.0, |entry| {
            had_live = entry.slot.is_live();
            change(entry);
            has_live = entry.slot.is_live();
        });
        self.live = self.live + usize::from(has_live) - usize::from(had_live);
    }

    fn update_low_entry(&mut self, index: usize, change: &mut dyn FnMut(&mut Entry)) {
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
