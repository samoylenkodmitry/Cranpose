// The state of a subcompose node while a measure pass uses it.

use std::cell::RefCell;

use cranpose_core::SubcomposeState;

use super::SubcomposeLayoutNodeInner;

// The node takes its state back when the pass ends, also from a policy that
// panicked and a subcomposition that failed: the state holds its live slots.
pub(super) struct LentState<'a> {
    node: &'a RefCell<SubcomposeLayoutNodeInner>,
    pub(super) state: SubcomposeState,
}

impl<'a> LentState<'a> {
    pub(super) fn new(node: &'a RefCell<SubcomposeLayoutNodeInner>) -> Self {
        let state = std::mem::take(&mut node.borrow_mut().state);
        Self { node, state }
    }
}

impl Drop for LentState<'_> {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.node.try_borrow_mut() {
            std::mem::swap(&mut inner.state, &mut self.state);
        }
    }
}
