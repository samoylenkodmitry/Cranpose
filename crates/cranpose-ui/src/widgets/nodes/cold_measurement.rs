//! What few measurements have: the parts for which a node's cache keeps no
//! room in place.

use cranpose_ui_layout::{BoundRange, Constraints, ConstraintsHold, HeldIntrinsic, IntrinsicKind};

use super::{
    measurement_words::{Contents, MeasurementWords},
    node_cache::{HAS_COLD_BIT, HAS_INNER_INTRINSICS_BIT, INTRINSICS_READ_BIT_SHIFTED, NodeCache},
};
use crate::layout::MeasuredNode;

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
}

// The key of the measurement and the other constraints for which it holds.
#[derive(Clone, Copy)]
pub(super) struct ColdAsked {
    pub(super) constraints: Constraints,
    pub(super) hold: Option<ConstraintsHold>,
}

#[derive(Clone, Copy)]
enum ColdSlot {
    New,
    Existing,
}

impl ColdMeasurement {
    fn with_entry<R>(key: usize, slot: ColdSlot, visit: impl FnOnce(&mut Self) -> R) -> R {
        let mut cold = match slot {
            ColdSlot::Existing => {
                crate::thread_state::with(|state| state.cold_measurements.borrow_mut().remove(&key))
                    .unwrap_or_default()
            }
            ColdSlot::New => Box::default(),
        };
        let result = visit(&mut cold);
        crate::thread_state::with(|state| {
            state.cold_measurements.borrow_mut().insert(key, cold);
        });
        result
    }

    pub(super) fn read_entry<R>(key: usize, visit: impl FnOnce(&Self) -> R) -> Option<R> {
        crate::thread_state::with(|state| {
            state
                .cold_measurements
                .borrow()
                .get(&key)
                .map(|cold| visit(cold))
        })
    }

    pub(super) fn remove_entry(key: usize) {
        let _: Option<()> = crate::thread_state::try_with(|state| {
            if let Ok(mut map) = state.cold_measurements.try_borrow_mut() {
                map.remove(&key);
            }
        });
    }

    pub(super) fn clear_intrinsics_entry(key: usize) {
        crate::thread_state::with(|state| {
            if let Some(cold) = state.cold_measurements.borrow_mut().get_mut(&key) {
                cold.intrinsics.clear();
            }
        });
    }

    pub(super) fn intrinsic_range(&self, kind: IntrinsicKind) -> Option<HeldIntrinsic> {
        self.find_range(entry_key(0, kind), kind.cross())
    }

    pub(super) fn inner_intrinsic_range(
        &self,
        slot: u8,
        kind: IntrinsicKind,
    ) -> Option<HeldIntrinsic> {
        self.find_range(entry_key(slot, kind), kind.cross())
    }

    pub(super) fn store_intrinsic_range(&mut self, kind: IntrinsicKind, held: HeldIntrinsic) {
        self.store_range(entry_key(0, kind), kind.cross(), held);
    }

    pub(super) fn store_inner_intrinsic_range(
        &mut self,
        slot: u8,
        kind: IntrinsicKind,
        held: HeldIntrinsic,
    ) {
        self.store_range(entry_key(slot, kind), kind.cross(), held);
    }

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
    reason = "sparse ColdMeasurement storage and intrinsic cache helpers live beside ColdMeasurement"
)]
impl NodeCache {
    #[inline]
    pub(super) fn cold_key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    #[inline]
    pub(super) fn has_cold(&self) -> bool {
        (self.revision_and_flags.get() & HAS_COLD_BIT) != 0
    }

    fn with_cold<R>(&self, visit: impl FnOnce(&mut ColdMeasurement) -> R) -> R {
        let slot = if self.has_cold() {
            ColdSlot::Existing
        } else {
            ColdSlot::New
        };
        let result = ColdMeasurement::with_entry(self.cold_key(), slot, visit);
        self.update_bits(0, HAS_COLD_BIT);
        result
    }

    fn read_cold<R>(&self, visit: impl FnOnce(&ColdMeasurement) -> R) -> Option<R> {
        self.has_cold()
            .then(|| ColdMeasurement::read_entry(self.cold_key(), visit))
            .flatten()
    }

    pub(crate) fn clear_cold(&self) {
        if self.has_cold() {
            ColdMeasurement::remove_entry(self.cold_key());
            self.update_bits(HAS_COLD_BIT, 0);
        }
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
        self.with_cold(|cold| {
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
    pub(super) fn clear_cached_intrinsics(&self) {
        self.update_bits(HAS_INNER_INTRINSICS_BIT, 0);
        if self.has_cold() {
            ColdMeasurement::clear_intrinsics_entry(self.cold_key());
        }
    }

    #[inline]
    pub(crate) fn intrinsic_range(&self, kind: IntrinsicKind) -> Option<HeldIntrinsic> {
        if (self.revision_and_flags.get() & (INTRINSICS_READ_BIT_SHIFTED | HAS_COLD_BIT))
            != (INTRINSICS_READ_BIT_SHIFTED | HAS_COLD_BIT)
        {
            return None;
        }
        self.read_cold(|cold| cold.intrinsic_range(kind)).flatten()
    }

    pub(crate) fn store_intrinsic_range(&self, kind: IntrinsicKind, held: HeldIntrinsic) {
        self.update_bits(0, INTRINSICS_READ_BIT_SHIFTED);
        self.with_cold(|cold| cold.store_intrinsic_range(kind, held));
    }

    #[inline]
    pub(crate) fn inner_intrinsic_range(
        &self,
        next: usize,
        kind: IntrinsicKind,
    ) -> Option<HeldIntrinsic> {
        if (self.revision_and_flags.get() & (HAS_INNER_INTRINSICS_BIT | HAS_COLD_BIT))
            != (HAS_INNER_INTRINSICS_BIT | HAS_COLD_BIT)
        {
            return None;
        }
        let slot = u8::try_from(next).ok().filter(|&s| s > 0 && s < 64)?;
        self.read_cold(|cold| cold.inner_intrinsic_range(slot, kind))
            .flatten()
    }

    pub(crate) fn store_inner_intrinsic_range(
        &self,
        next: usize,
        kind: IntrinsicKind,
        held: HeldIntrinsic,
    ) {
        if let Some(slot) = u8::try_from(next).ok().filter(|&s| s > 0 && s < 64) {
            self.update_bits(0, HAS_INNER_INTRINSICS_BIT);
            self.with_cold(|cold| cold.store_inner_intrinsic_range(slot, kind, held));
        }
    }
}
