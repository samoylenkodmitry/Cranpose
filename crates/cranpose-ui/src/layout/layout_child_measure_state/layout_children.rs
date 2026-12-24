// The list of a parent's children, whose records name the list.

use std::{num::NonZeroUsize, ptr::NonNull, rc::Rc};

use cranpose_core::NodeId;
use smallvec::SmallVec;

use super::{DeferredParentDataDrop, LayoutChildBinding};
use crate::{
    layout::LayoutBuilderState,
    modifier::SharedParentData,
    widgets::nodes::{LayoutParts, NodeChildren},
};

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

// Where a list of children stands, to tell it from another list. Nothing
// reads through the address.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ListAddress(NonZeroUsize);

// The children of a node as its last pass bound them, in their order. Up to
// two children fit inline in the 24-byte `SmallVec` header.
//
// A record names a list only while the list holds the child: the list takes a
// child in before the record names it, and releases the record before it lets
// the child go. So no record names a list that is gone, whose address may
// come back with another one. Each change goes through the methods here, and
// the list stands in its own box and never moves.
pub(in crate::layout) struct LayoutChildren {
    list: SmallVec<[Rc<LayoutParts>; 2]>,
}

const _: () = assert!(
    size_of::<LayoutChildren>() <= 24,
    "LayoutChildren stays at most 24 B"
);

impl LayoutChildren {
    pub(in crate::layout) fn with_capacity(count: usize) -> Box<Self> {
        Box::new(Self {
            list: SmallVec::with_capacity(count),
        })
    }

    #[inline]
    fn address(&self) -> ListAddress {
        ListAddress(NonNull::from(self).addr())
    }

    #[inline]
    pub(super) fn as_slice(&self) -> &[Rc<LayoutParts>] {
        &self.list
    }

    // Binds the children again whose records hold, from the first on: see
    // `LayoutParts::rebind_unchanged`. Gives how many it bound.
    #[inline]
    pub(super) fn rebind_first(
        &self,
        children: &NodeChildren,
        pass: (ChildPass, &LayoutBuilderState),
    ) -> usize {
        let holder = self.address();
        children
            .iter()
            .zip(&self.list)
            .take_while(|&(child_id, child)| child.rebind_unchanged((child_id, holder), pass))
            .count()
    }

    // Binds again the child at `position`, when it is `child_id` and its
    // record holds.
    #[inline]
    pub(super) fn rebind_unchanged(
        &self,
        (position, child_id): (usize, NodeId),
        pass: (ChildPass, &LayoutBuilderState),
    ) -> bool {
        self.list
            .get(position)
            .is_some_and(|child| child.rebind_unchanged((child_id, self.address()), pass))
    }

    // Binds the child `child_id`, as `binding` reads it, at `position`.
    pub(in crate::layout) fn bind(
        &mut self,
        (position, child_id): (usize, NodeId),
        binding: LayoutChildBinding<'_>,
        pass: (ChildPass, &LayoutBuilderState),
        dropped_data: &mut DeferredParentDataDrop,
    ) {
        let parts = binding.parts;
        if position == self.list.len() {
            self.list.push(Rc::clone(parts));
        } else if !Rc::ptr_eq(&self.list[position], parts) {
            self.move_or_insert(position, parts);
        }
        parts.bind_child((child_id, self.address()), binding, pass, dropped_data);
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
    pub(super) fn truncate(&mut self, len: usize, dropped_data: &mut DeferredParentDataDrop) {
        if len < self.list.len() {
            self.release_from(len, |old| dropped_data.defer(old));
        }
    }

    // Lets go of every child. The list keeps its room for up to `kept_room`
    // children.
    pub(super) fn release_all(&mut self, kept_room: usize) {
        self.release_from(0, drop);
        if self.list.capacity() > kept_room {
            self.list = SmallVec::new();
        }
    }

    // Lets go of the children from `len` on: each record that still names
    // this list starts over. A record leaves with its child, so a panic in
    // between leaves the rest to the next release.
    #[inline(never)]
    fn release_from(&mut self, len: usize, mut dropped: impl FnMut(SharedParentData)) {
        let address = self.address();
        while self.list.len() > len {
            let Some(child) = self.list.last() else {
                break;
            };
            let old = child.record().release_from(address);
            self.list.pop();
            if let Some(old) = old {
                dropped(old);
            }
        }
    }
}

// The records must not outlive the address that they name.
impl Drop for LayoutChildren {
    fn drop(&mut self) {
        self.release_from(0, drop);
    }
}
