//! What few measurements have: the parts for which a node's cache keeps no
//! room in place.

use cranpose_ui_layout::{BoundRange, Constraints, ConstraintsHold, HeldIntrinsic, IntrinsicKind};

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
pub(super) struct ColdMeasurement {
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

impl ColdMeasurement {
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
