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
    // The answer of an earlier measure that still holds, until the chain asks
    // the policy for other constraints.
    kept: Cell<Option<PolicyAnswer>>,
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

    pub(super) fn keeping(kept: Option<&PolicyAnswer>) -> Self {
        Self {
            kept: Cell::new(kept.copied()),
            ..Self::default()
        }
    }

    // The kept answer, if it is one for `constraints`. After other ones the
    // policy has measured the children again, and the kept answer is void.
    pub(super) fn kept_answer(&self, constraints: Constraints) -> Option<PolicyAnswer> {
        let kept = self
            .kept
            .take()
            .filter(|kept| kept.constraints == constraints)?;
        self.kept.set(Some(kept));
        self.policy.set(Some(kept));
        Some(kept)
    }

    // Whether the kept answer was all that the chain needed of the policy.
    pub(super) fn needed_no_policy(&self) -> bool {
        self.kept.get().is_some() && self.policy.get().is_some()
    }

    // What the measure policy answered in this measure.
    pub(super) fn new_answer(&self) -> Option<PolicyAnswer> {
        self.policy.get().filter(|_| !self.needed_no_policy())
    }
}
