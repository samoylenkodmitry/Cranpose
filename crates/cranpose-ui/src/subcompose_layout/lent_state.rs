// The state of a subcompose node while a measure pass uses it.

use std::cell::RefCell;

use cranpose_core::SubcomposeState;

use super::SubcomposeLayoutNodeInner;

pub(super) const LENT: &str = "a measure of this node has its state";

// The node takes its state back when the pass ends, also from a policy that
// panicked and a subcomposition that failed: the state holds its live slots.
pub(super) struct LentState<'a> {
    node: &'a RefCell<SubcomposeLayoutNodeInner>,
    state: Option<Box<SubcomposeState>>,
}

impl<'a> LentState<'a> {
    #[inline]
    pub(super) fn of(node: &'a RefCell<SubcomposeLayoutNodeInner>) -> Self {
        let state = node.borrow_mut().state.take();
        Self { node, state }
    }

    // An empty state where an outer pass of the same node has the node's.
    #[inline]
    pub(super) fn get(&mut self) -> &mut SubcomposeState {
        self.state.get_or_insert_default()
    }
}

impl Drop for LentState<'_> {
    #[inline]
    fn drop(&mut self) {
        if let Ok(mut inner) = self.node.try_borrow_mut() {
            inner.state = self.state.take();
        }
    }
}
