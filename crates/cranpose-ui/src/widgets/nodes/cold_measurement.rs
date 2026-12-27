//! What few measurements have: the parts for which a node's cache keeps no
//! room in place.

use cranpose_ui_layout::{BoundRange, Constraints, ConstraintsHold, HeldIntrinsic, IntrinsicKind};

use crate::layout::MeasuredNode;

const MAX_INTRINSICS: usize = 8;

#[derive(Clone, Copy)]
pub(super) struct CachedIntrinsic {
    tag: u8,
    range: BoundRange,
    value: f32,
}

const _: () = assert!(
    size_of::<CachedIntrinsic>() == 16,
    "CachedIntrinsic stays 16 B"
);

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
        let tag = kind.tag();
        let cross = kind.cross();
        self.intrinsics
            .iter()
            .find(|entry| entry.tag == tag && entry.range.contains(cross))
            .map(|entry| HeldIntrinsic {
                size: entry.value,
                range: entry.range,
            })
    }

    pub(super) fn store_intrinsic_range(&mut self, kind: IntrinsicKind, held: HeldIntrinsic) {
        let tag = kind.tag();
        let cross = kind.cross();
        if let Some(entry) = self
            .intrinsics
            .iter_mut()
            .find(|entry| entry.tag == tag && entry.range.contains(cross))
        {
            entry.range = held.range;
            entry.value = held.size;
            return;
        }
        if self.intrinsics.len() >= MAX_INTRINSICS {
            self.intrinsics.remove(0);
        }
        self.intrinsics.push(CachedIntrinsic {
            tag,
            range: held.range,
            value: held.size,
        });
    }
}
