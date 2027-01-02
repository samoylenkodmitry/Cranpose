use std::cell::{Cell, RefCell};

use cranpose_ui_layout::Constraints;
use smallvec::SmallVec;

use crate::{modifier::Size, widgets::nodes::PolicyAnswer};

// What one measure of a chain gave its coordinators and its measure policy,
// for the hold of the measure. Kept on the stack for the duration of that
// measure.
#[derive(Default)]
pub(super) struct ChainMeasureTrace {
    // Of the coordinators inside the outermost one, whose constraints are
    // the node's own.
    inside: RefCell<SmallVec<[Constraints; 2]>>,
    // The last answer of the measure policy in this measure.
    pub(super) policy: Cell<Option<PolicyAnswer>>,
}

impl ChainMeasureTrace {
    pub(super) fn note(&self, index: usize, constraints: Constraints) {
        let Some(index) = index.checked_sub(1) else {
            return;
        };
        let mut inside = self.inside.borrow_mut();
        if inside.len() <= index {
            inside.resize(index + 1, Constraints::tight(0.0, 0.0));
        }
        inside[index] = constraints;
    }

    // The constraints of the coordinator `index` inside the outermost one.
    pub(super) fn inside(&self, index: usize) -> Constraints {
        let inside = self.inside.borrow();
        inside
            .get(index)
            .copied()
            .unwrap_or_else(|| Constraints::tight(0.0, 0.0))
    }

    pub(super) fn inner_size(&self) -> Option<Size> {
        self.policy.get().map(|answer| answer.size)
    }
}
