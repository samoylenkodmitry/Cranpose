// The list of a parent's children, stored inline inside `LayoutRuntimeState`.

use std::rc::Rc;

use cranpose_core::NodeId;
use smallvec::SmallVec;

use super::{DeferredParentDataDrop, LayoutChildBinding};
use crate::{modifier::SharedParentData, widgets::nodes::LayoutParts};

// What a node binds its children for.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::layout) enum ChildPass {
    // A measure of the node, which records how it read each child, for a
    // later keep of its measurement.
    #[default]
    Measure,
    // An intrinsic size of the node, which its parent asks: the record of
    // the node's last measure stays as it was.
    Intrinsics,
}

// The children of a node as its last pass bound them, in their order. Up to
// two children fit inline in the 24-byte `SmallVec` header inside
// `LayoutRuntimeState` with no heap allocation; 3+ spill to the `SmallVec`'s
// own buffer.
//
// Each child's `LayoutChildMeasureState` names its parent by `NodeId` (rather
// than a heap address), and `LayoutNode::drop` / `release_for_recycle` clear
// bound child records before the parent's `NodeId` can be reused.
#[derive(Default)]
pub(in crate::layout) struct LayoutChildren {
    list: SmallVec<[Rc<LayoutParts>; 2]>,
}

const _: () = assert!(
    size_of::<LayoutChildren>() <= 24,
    "LayoutChildren stays at most 24 B"
);

impl LayoutChildren {
    #[inline]
    pub(super) fn as_slice(&self) -> &[Rc<LayoutParts>] {
        &self.list
    }

    #[inline]
    pub(super) fn reserve_for(&mut self, count: usize) {
        if count > self.list.capacity() {
            if self.list.is_empty() {
                self.list.reserve_exact(count);
            } else {
                self.list.reserve(count - self.list.len());
            }
        }
    }

    // Whether the child at `position` is still bound to `child_id` under
    // `parent_id` with up-to-date parent data.
    #[inline]
    pub(super) fn is_still_bound(
        &self,
        parent_id: NodeId,
        (position, child_id): (usize, NodeId),
    ) -> bool {
        self.list
            .get(position)
            .is_some_and(|child| child.is_still_bound((child_id, parent_id)))
    }

    // Binds the child `child_id`, as `binding` reads it, at `position`.
    #[inline]
    pub(in crate::layout) fn bind(
        &mut self,
        parent_id: NodeId,
        (position, child_id): (usize, NodeId),
        binding: LayoutChildBinding<'_>,
        dropped_data: &mut DeferredParentDataDrop,
    ) {
        let parts = binding.parts;
        if position == self.list.len() {
            self.list.push(Rc::clone(parts));
        } else if !Rc::ptr_eq(&self.list[position], parts) {
            self.move_or_insert(position, parts);
        }
        parts.bind_child((child_id, parent_id), binding, dropped_data);
    }

    // Puts `parts`, a child's, at `position`: from further on, where the
    // child was, or as a new entry.
    #[inline(never)]
    fn move_or_insert(&mut self, position: usize, parts: &Rc<LayoutParts>) {
        let from = match self.list[position..]
            .iter()
            .position(|child| Rc::ptr_eq(child, parts))
        {
            Some(offset) => position + offset,
            None => {
                self.list.push(Rc::clone(parts));
                self.list.len() - 1
            }
        };
        self.list.swap(position, from);
    }

    // Lets go of the children from `len` on. Inlined: a bind nearly always
    // keeps every child.
    #[inline]
    pub(super) fn truncate(
        &mut self,
        parent_id: NodeId,
        len: usize,
        dropped_data: &mut DeferredParentDataDrop,
    ) {
        if len < self.list.len() {
            self.release_from(parent_id, len, |old| dropped_data.defer(old));
        }
    }

    // Lets go of every child. The list keeps its room for up to `kept_room`
    // children.
    pub(super) fn release_all(&mut self, parent_id: Option<NodeId>, kept_room: usize) {
        if let Some(parent_id) = parent_id {
            if !self.list.is_empty() {
                self.release_from(parent_id, 0, drop);
            }
        } else {
            self.list.clear();
        }
        if self.list.capacity() > kept_room {
            self.list = SmallVec::new();
        }
    }

    // Lets go of the children from `len` on: each record that still names
    // `parent_id` starts over. A record leaves with its child, so a panic in
    // between leaves the rest to the next release.
    #[inline(never)]
    fn release_from(
        &mut self,
        parent_id: NodeId,
        len: usize,
        mut dropped: impl FnMut(SharedParentData),
    ) {
        while self.list.len() > len {
            let Some(child) = self.list.last() else {
                break;
            };
            let old = child.record().release_from(parent_id);
            self.list.pop();
            if let Some(old) = old {
                dropped(old);
            }
        }
    }
}
