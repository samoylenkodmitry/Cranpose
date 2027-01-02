//! What few measurements have: the parts for which a node's cache keeps no
//! room in place.

#[cfg(target_pointer_width = "64")]
use std::{cell::Cell, num::NonZeroU32};

use cranpose_ui_layout::{
    AlignmentLines, BoundRange, Constraints, ConstraintsHold, HeldIntrinsic, IntrinsicKind,
};

use super::{
    measurement_words::{Contents, MeasuredHold, MeasurementWords},
    node_cache::{
        HAS_INNER_INTRINSICS_BIT, HAS_NONZERO_OFFSET_BIT, INTRINSICS_READ_BIT_SHIFTED, NodeCache,
    },
};
use crate::{layout::MeasuredNode, modifier::Size};

const MAX_INTRINSICS: usize = 8;

#[derive(Clone, Copy)]
pub(super) struct CachedIntrinsic {
    // Low 2 bits: `IntrinsicKind::tag()`; upper 6 bits: `0` for the node's own
    // outer intrinsic, or `next_index` (`1..64`) for an `IntrinsicSize` link.
    tag: u8,
    range: BoundRange,
    value: f32,
}

const _: () = assert!(
    size_of::<CachedIntrinsic>() == 16,
    "CachedIntrinsic stays 16 B"
);

#[inline]
fn entry_key(slot: u8, kind: IntrinsicKind) -> u8 {
    (slot << 2) | kind.tag()
}

#[derive(Default)]
pub(crate) struct ColdMeasurement {
    pub(super) seen: MeasuredNode,
    pub(super) asked: Option<Box<ColdAsked>>,
    pub(super) intrinsics: Vec<CachedIntrinsic>,
    // Of a node whose modifiers have placed its content elsewhere.
    answer: Option<Box<PolicyAnswer>>,
}

// What the measure policy of a node answered at the node's last measure.
#[derive(Clone, Copy)]
pub(crate) struct PolicyAnswer {
    pub(crate) constraints: Constraints,
    pub(crate) size: Size,
    // The baselines that the policy gave itself.
    pub(crate) own_lines: AlignmentLines,
}

// The key of the measurement and the other constraints for which it holds.
#[derive(Clone, Copy)]
pub(super) struct ColdAsked {
    pub(super) constraints: Constraints,
    pub(super) hold: Option<ConstraintsHold>,
}

// Indexed slab with a free list for sparse `ColdMeasurement` payloads, keeping
// `NodeCache` to a 4-byte `Option<NonZeroU32>` slot index with O(1) lookup,
// update and removal.
#[cfg(target_pointer_width = "64")]
pub(crate) struct ColdMeasurements {
    entries: Vec<Option<ColdMeasurement>>,
    free: Vec<u32>,
}

#[cfg(target_pointer_width = "64")]
impl ColdMeasurements {
    pub(crate) const fn new() -> Self {
        Self {
            entries: Vec::new(),
            free: Vec::new(),
        }
    }

    #[inline]
    fn get(&self, slot: NonZeroU32) -> Option<&ColdMeasurement> {
        let idx = usize::try_from(slot.get() - 1).ok()?;
        self.entries.get(idx).and_then(Option::as_ref)
    }

    #[inline]
    fn get_mut(&mut self, slot: NonZeroU32) -> Option<&mut ColdMeasurement> {
        let idx = usize::try_from(slot.get() - 1).ok()?;
        self.entries.get_mut(idx).and_then(Option::as_mut)
    }

    fn entry_or_alloc_mut(&mut self, slot: &Cell<Option<NonZeroU32>>) -> &mut ColdMeasurement {
        let idx = match slot.get() {
            Some(raw) => usize::try_from(raw.get() - 1).expect("slab slot fits usize"),
            None => self.alloc_slot(slot),
        };
        self.entries[idx].get_or_insert_with(ColdMeasurement::default)
    }

    fn alloc_slot(&mut self, slot: &Cell<Option<NonZeroU32>>) -> usize {
        if let Some(free_idx) = self.free.pop() {
            let idx = usize::try_from(free_idx).expect("slab slot fits usize");
            self.entries[idx] = Some(ColdMeasurement::default());
            let raw = NonZeroU32::new(free_idx + 1).expect("slab slot index is non-zero");
            slot.set(Some(raw));
            return idx;
        }
        let idx = self.entries.len();
        let raw_id = u32::try_from(idx + 1).expect("cold measurement slab overflow");
        let raw = NonZeroU32::new(raw_id).expect("slab slot index is non-zero");
        self.entries.push(Some(ColdMeasurement::default()));
        slot.set(Some(raw));
        idx
    }

    fn remove(&mut self, slot: &Cell<Option<NonZeroU32>>) {
        let Some(raw) = slot.take() else {
            return;
        };
        let idx = raw.get() - 1;
        if let Ok(index) = usize::try_from(idx)
            && let Some(entry) = self.entries.get_mut(index)
            && entry.take().is_some()
        {
            self.free.push(idx);
        }
    }
}

impl ColdMeasurement {
    fn find_range(&self, key: u8, cross: f32) -> Option<HeldIntrinsic> {
        self.intrinsics
            .iter()
            .find(|entry| entry.tag == key && entry.range.contains(cross))
            .map(|entry| HeldIntrinsic {
                size: entry.value,
                range: entry.range,
            })
    }

    fn store_range(&mut self, key: u8, cross: f32, held: HeldIntrinsic) {
        if let Some(entry) = self
            .intrinsics
            .iter_mut()
            .find(|entry| entry.tag == key && entry.range.contains(cross))
        {
            entry.range = held.range;
            entry.value = held.size;
            return;
        }
        if self.intrinsics.len() >= MAX_INTRINSICS {
            self.intrinsics.remove(0);
        }
        self.intrinsics.push(CachedIntrinsic {
            tag: key,
            range: held.range,
            value: held.size,
        });
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "cold measurement storage and intrinsic cache helpers live beside ColdMeasurement"
)]
impl NodeCache {
    #[cfg(target_pointer_width = "64")]
    #[inline]
    fn read_cold<R>(&self, visit: impl FnOnce(&ColdMeasurement) -> R) -> Option<R> {
        let slot = self.cold_slot.get()?;
        crate::thread_state::try_with(|state| {
            state
                .cold_measurements
                .try_borrow()
                .ok()
                .and_then(|entries| entries.get(slot).map(visit))
        })
        .flatten()
    }

    #[cfg(not(target_pointer_width = "64"))]
    #[inline]
    fn read_cold<R>(&self, visit: impl FnOnce(&ColdMeasurement) -> R) -> Option<R> {
        let cold = self.cold.take()?;
        let result = visit(&cold);
        self.cold.set(Some(cold));
        Some(result)
    }

    #[cfg(target_pointer_width = "64")]
    #[inline]
    fn mutate_existing_cold(&self, f: impl FnOnce(&mut ColdMeasurement)) {
        let Some(slot) = self.cold_slot.get() else {
            return;
        };
        let _: Option<()> = crate::thread_state::try_with(|state| {
            if let Ok(mut entries) = state.cold_measurements.try_borrow_mut()
                && let Some(cold) = entries.get_mut(slot)
            {
                f(cold);
            }
        });
    }

    #[cfg(not(target_pointer_width = "64"))]
    #[inline]
    fn mutate_existing_cold(&self, f: impl FnOnce(&mut ColdMeasurement)) {
        if let Some(mut cold) = self.cold.take() {
            f(&mut cold);
            self.cold.set(Some(cold));
        }
    }

    #[cfg(target_pointer_width = "64")]
    #[inline]
    fn mutate_or_alloc_cold(&self, f: impl FnOnce(&mut ColdMeasurement)) {
        let _: Option<()> = crate::thread_state::try_with(|state| {
            if let Ok(mut entries) = state.cold_measurements.try_borrow_mut() {
                f(entries.entry_or_alloc_mut(&self.cold_slot));
            }
        });
    }

    #[cfg(not(target_pointer_width = "64"))]
    #[inline]
    fn mutate_or_alloc_cold(&self, f: impl FnOnce(&mut ColdMeasurement)) {
        let mut cold = self.cold.take().unwrap_or_default();
        f(&mut cold);
        self.cold.set(Some(cold));
    }

    #[cfg(target_pointer_width = "64")]
    #[cold]
    #[inline(never)]
    fn remove_cold_slot(&self) {
        let _: Option<()> = crate::thread_state::try_with(|state| {
            if let Ok(mut entries) = state.cold_measurements.try_borrow_mut() {
                entries.remove(&self.cold_slot);
            }
        });
    }

    #[cfg(target_pointer_width = "64")]
    #[inline]
    pub(crate) fn clear_cold(&self) {
        if self.cold_slot.get().is_some() {
            self.remove_cold_slot();
        }
    }

    #[cfg(not(target_pointer_width = "64"))]
    #[inline]
    pub(crate) fn clear_cold(&self) {
        self.cold.set(None);
    }

    #[cold]
    #[inline(never)]
    pub(super) fn cold_seen(&self) -> MeasuredNode {
        self.read_cold(|cold| cold.seen).unwrap_or_default()
    }

    #[cold]
    #[inline(never)]
    pub(super) fn cold_asked(&self) -> Option<ColdAsked> {
        self.read_cold(|cold| cold.asked.as_deref().copied())
            .flatten()
    }

    #[cold]
    #[inline(never)]
    pub(super) fn write_cold(
        &self,
        constraints: Constraints,
        measured: &MeasuredNode,
        hold: Option<ConstraintsHold>,
    ) {
        let words = MeasurementWords::without_cold(constraints, measured, hold.as_ref());
        self.words.set(words);
        self.mutate_or_alloc_cold(|cold| {
            if words.contents().has(Contents::COLD_SEEN) {
                cold.seen = *measured;
            }
            if words.contents().has(Contents::COLD_ASKED) {
                let asked = ColdAsked { constraints, hold };
                match &mut cold.asked {
                    Some(room) => **room = asked,
                    None => cold.asked = Some(Box::new(asked)),
                }
            }
        });
    }

    #[cold]
    #[inline(never)]
    pub(super) fn write_measured_cold(
        &self,
        constraints: Constraints,
        measured: &MeasuredNode,
        hold: &MeasuredHold,
    ) {
        self.write_cold(
            constraints,
            measured,
            hold.to_constraints_hold(constraints, measured.size),
        );
    }

    #[cold]
    #[inline(never)]
    pub(super) fn write_held_measurement_cold(
        &self,
        constraints: Constraints,
        measured: &MeasuredNode,
        hold: &MeasuredHold,
    ) -> (u32, u32) {
        self.write_measured_cold(constraints, measured, hold);
        let offset_bit = if (measured.offset.x.to_bits() | measured.offset.y.to_bits()) != 0 {
            HAS_NONZERO_OFFSET_BIT
        } else {
            0
        };
        (self.revision_and_flags.get(), offset_bit)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn held_max_ranges_cold(
        &self,
        words: MeasurementWords,
        size: Size,
    ) -> Option<(BoundRange, BoundRange)> {
        if words.contents().has(Contents::COLD_HOLD) {
            let hold = self.cold_asked()?.hold?;
            return Some((hold.width.max, hold.height.max));
        }
        let seen = if words.contents().has(Contents::COLD_SEEN) {
            self.cold_seen().size
        } else {
            size
        };
        words.max_ranges(seen)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn clear_cached_intrinsics(&self) {
        self.update_bits(HAS_INNER_INTRINSICS_BIT, 0);
        self.mutate_existing_cold(|cold| {
            cold.intrinsics.clear();
        });
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn policy_answer(&self) -> Option<PolicyAnswer> {
        self.read_cold(|cold| cold.answer.as_deref().copied())
            .flatten()
    }

    // Keeps the answer of the measure policy, for a node whose content moves.
    #[cold]
    #[inline(never)]
    pub(crate) fn keep_policy_answer(&self, answer: PolicyAnswer) {
        self.mutate_or_alloc_cold(|cold| match &mut cold.answer {
            Some(room) => **room = answer,
            None => cold.answer = Some(Box::new(answer)),
        });
    }

    // Puts `answer` in the place of the one that the node keeps, if any.
    #[inline]
    pub(crate) fn renew_policy_answer(&self, answer: PolicyAnswer) {
        self.mutate_existing_cold(|cold| {
            if let Some(room) = &mut cold.answer {
                **room = answer;
            }
        });
    }

    #[inline]
    fn read_intrinsic(&self, slot: u8, kind: IntrinsicKind) -> Option<HeldIntrinsic> {
        let tag = entry_key(slot, kind);
        let cross = kind.cross();
        self.read_cold(|cold| cold.find_range(tag, cross)).flatten()
    }

    #[inline]
    pub(crate) fn intrinsic_range(&self, kind: IntrinsicKind) -> Option<HeldIntrinsic> {
        if (self.revision_and_flags.get() & INTRINSICS_READ_BIT_SHIFTED) == 0 {
            return None;
        }
        self.read_intrinsic(0, kind)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn store_intrinsic_range(&self, kind: IntrinsicKind, held: HeldIntrinsic) {
        self.update_bits(0, INTRINSICS_READ_BIT_SHIFTED);
        let tag = entry_key(0, kind);
        let cross = kind.cross();
        self.mutate_or_alloc_cold(|cold| {
            cold.store_range(tag, cross, held);
        });
    }

    #[inline]
    pub(crate) fn inner_intrinsic_range(
        &self,
        next: usize,
        kind: IntrinsicKind,
    ) -> Option<HeldIntrinsic> {
        if (self.revision_and_flags.get() & HAS_INNER_INTRINSICS_BIT) == 0 {
            return None;
        }
        let slot = u8::try_from(next).ok().filter(|&s| s > 0 && s < 64)?;
        self.read_intrinsic(slot, kind)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn store_inner_intrinsic_range(
        &self,
        next: usize,
        kind: IntrinsicKind,
        held: HeldIntrinsic,
    ) {
        if let Some(slot) = u8::try_from(next).ok().filter(|&s| s > 0 && s < 64) {
            self.update_bits(0, HAS_INNER_INTRINSICS_BIT);
            let tag = entry_key(slot, kind);
            let cross = kind.cross();
            self.mutate_or_alloc_cold(|cold| {
                cold.store_range(tag, cross, held);
            });
        }
    }
}
