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

enum ColdOp {
    TakeExisting,
    Put(Box<ColdMeasurement>),
    Remove,
    ClearIntrinsics,
    ReadSeen,
    ReadAsked,
    ReadIntrinsic { tag: u8, cross: f32 },
}

enum ColdReply {
    None,
    Entry(Box<ColdMeasurement>),
    Seen(MeasuredNode),
    Asked(Option<ColdAsked>),
    Intrinsic(Option<HeldIntrinsic>),
}

#[cold]
#[inline(never)]
fn run_cold_op(key: usize, op: ColdOp) -> ColdReply {
    crate::thread_state::try_with(|state| {
        let Ok(mut entries) = state.cold_measurements.try_borrow_mut() else {
            return ColdReply::None;
        };
        let found = entries.binary_search_by_key(&key, |&(k, _)| k);
        match op {
            ColdOp::TakeExisting => ColdReply::Entry(match found {
                Ok(index) => entries.remove(index).1,
                Err(_) => Box::default(),
            }),
            ColdOp::Put(cold) => {
                match found {
                    Ok(index) => entries[index].1 = cold,
                    Err(index) => entries.insert(index, (key, cold)),
                }
                ColdReply::None
            }
            ColdOp::Remove => {
                if let Ok(index) = found {
                    entries.remove(index);
                }
                ColdReply::None
            }
            ColdOp::ClearIntrinsics => {
                if let Ok(index) = found {
                    entries[index].1.intrinsics.clear();
                }
                ColdReply::None
            }
            ColdOp::ReadSeen => ColdReply::Seen(match found {
                Ok(index) => entries[index].1.seen,
                Err(_) => MeasuredNode::default(),
            }),
            ColdOp::ReadAsked => ColdReply::Asked(
                found
                    .ok()
                    .and_then(|index| entries[index].1.asked.as_deref().copied()),
            ),
            ColdOp::ReadIntrinsic { tag, cross } => ColdReply::Intrinsic(
                found
                    .ok()
                    .and_then(|index| entries[index].1.find_range(tag, cross)),
            ),
        }
    })
    .unwrap_or(ColdReply::None)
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

    fn take_cold(&self) -> Box<ColdMeasurement> {
        if !self.has_cold() {
            return Box::default();
        }
        match run_cold_op(self.cold_key(), ColdOp::TakeExisting) {
            ColdReply::Entry(cold) => cold,
            _ => Box::default(),
        }
    }

    fn finish_cold(&self, cold: Box<ColdMeasurement>) {
        let _ = run_cold_op(self.cold_key(), ColdOp::Put(cold));
        self.update_bits(0, HAS_COLD_BIT);
    }

    pub(crate) fn clear_cold(&self) {
        if self.has_cold() {
            let _ = run_cold_op(self.cold_key(), ColdOp::Remove);
            self.update_bits(HAS_COLD_BIT, 0);
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn cold_seen(&self) -> MeasuredNode {
        if !self.has_cold() {
            return MeasuredNode::default();
        }
        match run_cold_op(self.cold_key(), ColdOp::ReadSeen) {
            ColdReply::Seen(seen) => seen,
            _ => MeasuredNode::default(),
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn cold_asked(&self) -> Option<ColdAsked> {
        if !self.has_cold() {
            return None;
        }
        match run_cold_op(self.cold_key(), ColdOp::ReadAsked) {
            ColdReply::Asked(asked) => asked,
            _ => None,
        }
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
        let mut cold = self.take_cold();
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
        self.finish_cold(cold);
    }

    #[cold]
    #[inline(never)]
    pub(super) fn clear_cached_intrinsics(&self) {
        self.update_bits(HAS_INNER_INTRINSICS_BIT, 0);
        if self.has_cold() {
            let _ = run_cold_op(self.cold_key(), ColdOp::ClearIntrinsics);
        }
    }

    fn read_intrinsic(&self, slot: u8, kind: IntrinsicKind) -> Option<HeldIntrinsic> {
        match run_cold_op(
            self.cold_key(),
            ColdOp::ReadIntrinsic {
                tag: entry_key(slot, kind),
                cross: kind.cross(),
            },
        ) {
            ColdReply::Intrinsic(held) => held,
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn intrinsic_range(&self, kind: IntrinsicKind) -> Option<HeldIntrinsic> {
        if (self.revision_and_flags.get() & (INTRINSICS_READ_BIT_SHIFTED | HAS_COLD_BIT))
            != (INTRINSICS_READ_BIT_SHIFTED | HAS_COLD_BIT)
        {
            return None;
        }
        self.read_intrinsic(0, kind)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn store_intrinsic_range(&self, kind: IntrinsicKind, held: HeldIntrinsic) {
        self.update_bits(0, INTRINSICS_READ_BIT_SHIFTED);
        let mut cold = self.take_cold();
        cold.store_range(entry_key(0, kind), kind.cross(), held);
        self.finish_cold(cold);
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
            let mut cold = self.take_cold();
            cold.store_range(entry_key(slot, kind), kind.cross(), held);
            self.finish_cold(cold);
        }
    }
}
