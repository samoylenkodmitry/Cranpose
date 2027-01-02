// The measure policy of a node whose content moves. It answers as it did at the
// node's last measure, until the modifiers ask it for other constraints.

use std::cell::Cell;

use cranpose_ui_layout::{Constraints, HeldIntrinsic};

use super::coordinator_chain::{ChainLeaf, CoordinatorFrame, PolicyLeaf};
use crate::{
    modifier::Size,
    widgets::nodes::{IntrinsicKind, PolicyAnswer},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Unasked,
    Answered,
    // The policy has measured the children again.
    Void,
}

pub(super) struct KeptPolicy<'a> {
    policy: PolicyLeaf<'a>,
    answer: PolicyAnswer,
    state: Cell<Use>,
}

impl<'a> KeptPolicy<'a> {
    pub(super) fn new(policy: PolicyLeaf<'a>, answer: PolicyAnswer) -> Self {
        Self {
            policy,
            answer,
            state: Cell::new(Use::Unasked),
        }
    }

    // Whether the kept answer was all that the chain needed of the policy.
    pub(super) fn stands(&self) -> bool {
        self.state.get() == Use::Answered
    }
}

impl ChainLeaf for KeptPolicy<'_> {
    fn measure_leaf(&self, frame: &CoordinatorFrame<'_>, constraints: Constraints) -> Size {
        if self.state.get() != Use::Void && self.answer.constraints == constraints {
            self.state.set(Use::Answered);
            frame.note_kept_answer(self.answer);
            return self.answer.size;
        }
        self.state.set(Use::Void);
        self.policy.measure(frame, constraints)
    }

    fn intrinsic_range(&self, kind: IntrinsicKind) -> HeldIntrinsic {
        self.policy.intrinsic_range(kind)
    }
}
