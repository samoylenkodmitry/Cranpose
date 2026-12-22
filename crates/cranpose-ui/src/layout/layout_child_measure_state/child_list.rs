// Copyable slice view of a parent's bound children for the duration of one
// layout pass. Holds pinned `PartsRef`s populated once in `bind_layout_children`
// so measure, intrinsics, alignment lines and placement never touch thread-local
// storage or borrow `ChildSpanPool`/`PartsSlab` per child.

use crate::widgets::nodes::{PartsHandle, PartsRef, debug_assert_layout_read_guard};

#[derive(Clone, Copy)]
pub(in crate::layout) struct ChildList<'a> {
    parent: PartsHandle,
    bound: &'a [PartsRef],
    has_parent_data: bool,
}

impl<'a> ChildList<'a> {
    #[inline]
    pub(in crate::layout) fn empty(parent: PartsHandle) -> Self {
        Self {
            parent,
            bound: &[],
            has_parent_data: false,
        }
    }

    #[inline]
    pub(super) fn from_bound(parent: PartsHandle, bound: &'a [PartsRef]) -> Self {
        Self {
            parent,
            bound,
            has_parent_data: false,
        }
    }

    #[inline]
    pub(super) fn with_parent_data(mut self) -> Self {
        self.has_parent_data = true;
        self
    }

    #[inline]
    pub(in crate::layout) fn parent(self) -> PartsHandle {
        self.parent
    }

    #[inline]
    pub(in crate::layout) fn bound(self) -> &'a [PartsRef] {
        self.bound
    }

    #[inline]
    pub(in crate::layout) fn len(self) -> usize {
        self.bound.len()
    }

    #[inline]
    pub(in crate::layout) fn is_empty(self) -> bool {
        self.bound.is_empty()
    }

    #[inline]
    pub(in crate::layout) fn has_parent_data(self) -> bool {
        self.has_parent_data
    }

    #[inline]
    pub(in crate::layout) fn live_child(self, index: usize) -> Option<&'a PartsRef> {
        debug_assert_layout_read_guard();
        let child = self.bound.get(index)?;
        (child.is_live() && child.parts().record().parent() == Some(self.parent)).then_some(child)
    }
}
