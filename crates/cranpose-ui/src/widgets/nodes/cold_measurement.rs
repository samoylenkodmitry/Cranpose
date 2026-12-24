//! What few measurements have: the parts for which a node's cache keeps no
//! room in place.

use cranpose_ui_layout::{Constraints, ConstraintsHold};

use super::intrinsic_kind::IntrinsicKind;
use crate::layout::MeasuredNode;

#[derive(Default)]
pub(super) struct ColdMeasurement {
    pub(super) seen: MeasuredNode,
    pub(super) asked: Option<Box<ColdAsked>>,
    pub(super) intrinsics: Vec<(IntrinsicKind, f32)>,
}

// The key of the measurement and the other constraints for which it holds.
#[derive(Clone, Copy)]
pub(super) struct ColdAsked {
    pub(super) constraints: Constraints,
    pub(super) hold: Option<ConstraintsHold>,
}

impl ColdMeasurement {
    pub(super) fn intrinsic(&self, kind: IntrinsicKind) -> Option<f32> {
        self.intrinsics
            .iter()
            .find(|(stored, _)| *stored == kind)
            .map(|(_, value)| *value)
    }

    pub(super) fn store_intrinsic(&mut self, kind: IntrinsicKind, value: f32) {
        match self
            .intrinsics
            .iter_mut()
            .find(|(stored, _)| *stored == kind)
        {
            Some((_, stored)) => *stored = value,
            None => self.intrinsics.push((kind, value)),
        }
    }
}
