// Copyable handle to a parent's bound child span for the duration of a
// layout pass. Holds no borrow of `ChildSpanPool` across callbacks; reads
// index into the thread-local pool under short borrows while `LayoutReadGuard`
// prevents physical span reuse.

use crate::{
    thread_state::{self, UiThreadState},
    widgets::nodes::{
        ChildSpan, LayoutParts, PartsHandle, PartsIndex, PartsRef, PartsSlab,
        debug_assert_layout_read_guard,
    },
};

const CHILD_LIST_HAS_PARENT_DATA_BIT: u32 = 1 << 31;
const CHILD_LIST_LEN_MASK: u32 = !CHILD_LIST_HAS_PARENT_DATA_BIT;

#[derive(Clone, Copy)]
pub(in crate::layout) struct ChildList {
    parent: PartsHandle,
    span: Option<ChildSpan>,
    len_and_flags: u32,
}

impl ChildList {
    #[inline]
    pub(in crate::layout) fn empty(parent: PartsHandle) -> Self {
        Self {
            parent,
            span: None,
            len_and_flags: 0,
        }
    }

    #[inline]
    pub(super) fn from_bound(parent: PartsHandle, span: Option<ChildSpan>, len: usize) -> Self {
        let len_u32 = u32::try_from(len).expect("child list len fits in 31 bits");
        debug_assert_eq!(len_u32 & CHILD_LIST_HAS_PARENT_DATA_BIT, 0);
        Self {
            parent,
            span,
            len_and_flags: len_u32,
        }
    }

    #[inline]
    pub(super) fn with_parent_data(mut self) -> Self {
        self.len_and_flags |= CHILD_LIST_HAS_PARENT_DATA_BIT;
        self
    }

    #[cfg(test)]
    #[inline]
    pub(in crate::layout) fn of(parent: &PartsRef) -> Self {
        debug_assert_layout_read_guard();
        let Some(span) = parent.child_span() else {
            return Self::empty(parent.handle());
        };
        let len = thread_state::with_state(|state| state.child_spans.borrow().len_u32(span));
        Self {
            parent: parent.handle(),
            span: Some(span),
            len_and_flags: len | CHILD_LIST_HAS_PARENT_DATA_BIT,
        }
    }

    #[inline]
    pub(in crate::layout) fn parent(self) -> PartsHandle {
        self.parent
    }

    #[inline]
    pub(in crate::layout) fn span(self) -> Option<ChildSpan> {
        self.span
    }

    #[inline]
    pub(in crate::layout) fn len(self) -> usize {
        (self.len_and_flags & CHILD_LIST_LEN_MASK) as usize
    }

    #[inline]
    pub(in crate::layout) fn is_empty(self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub(in crate::layout) fn has_parent_data(self) -> bool {
        (self.len_and_flags & CHILD_LIST_HAS_PARENT_DATA_BIT) != 0
    }

    #[inline]
    pub(in crate::layout) fn resolve(self, index: usize) -> Option<PartsRef> {
        debug_assert_layout_read_guard();
        let span = self.span?;
        if index >= self.len() {
            return None;
        }
        thread_state::with_state(|state| {
            let handle = state.child_spans.borrow().get(span, index)?;
            let slab = state.parts_slab.borrow();
            let (chunk, slot) = slab.live_chunk_and_slot(handle)?;
            (slot.parts.record().parent() == Some(self.parent))
                .then(|| PartsSlab::pin_chunk(chunk, handle))
        })
    }

    #[inline]
    pub(in crate::layout) fn with_live<R>(
        self,
        index: usize,
        read: impl FnOnce(&LayoutParts, PartsIndex) -> R,
    ) -> Option<R> {
        self.with_live_in_state(index, |_, parts, key| read(parts, key))
    }

    #[inline]
    pub(in crate::layout) fn with_live_in_state<R>(
        self,
        index: usize,
        read: impl FnOnce(&UiThreadState, &LayoutParts, PartsIndex) -> R,
    ) -> Option<R> {
        debug_assert_layout_read_guard();
        let span = self.span?;
        if index >= self.len() {
            return None;
        }
        thread_state::with_state(|state| {
            let handle = state.child_spans.borrow().get(span, index)?;
            let slab = state.parts_slab.borrow();
            let slot = slab.live_slot(handle)?;
            if slot.parts.record().parent() != Some(self.parent) {
                return None;
            }
            Some(read(state, &slot.parts, handle.index()))
        })
    }
}
