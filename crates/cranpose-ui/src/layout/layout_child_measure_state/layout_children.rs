// The list of a parent's children, whose records name the parent's `NodeId`.

use std::rc::Rc;

use cranpose_core::{NodeId, PackedNodeId};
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

// The children of a node as its last pass bound them, in their order. Up to
// two children fit inline in the 24-byte `SmallVec` header.
//
// Each child's record names the parent's `NodeId` while this list holds the
// child, and `LayoutNode::drop`, `prepare_for_recycle`, and `NodeId` changes
// release every child record before the parent's `NodeId` can be reused.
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
    pub(super) fn as_slice(&self) -> &[Rc<LayoutParts>] {
        &self.list
    }

    // Binds the children again whose records hold, from the first on: see
    // `LayoutParts::rebind_unchanged`. Gives how many it bound.
    #[inline]
    pub(super) fn rebind_first(
        &self,
        holder: PackedNodeId,
        children: &NodeChildren,
        pass: (ChildPass, &LayoutBuilderState),
    ) -> usize {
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
        holder: PackedNodeId,
        (position, child_id): (usize, NodeId),
        pass: (ChildPass, &LayoutBuilderState),
    ) -> bool {
        self.list
            .get(position)
            .is_some_and(|child| child.rebind_unchanged((child_id, holder), pass))
    }

    // Binds the child `child_id`, as `binding` reads it, at `position`.
    pub(in crate::layout) fn bind(
        &mut self,
        holder: PackedNodeId,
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
        parts.bind_child((child_id, holder), binding, pass, dropped_data);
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
        holder: PackedNodeId,
        len: usize,
        dropped_data: &mut DeferredParentDataDrop,
    ) {
        if len < self.list.len() {
            self.release_from(holder, len, |old| dropped_data.defer(old));
        }
    }

    // Lets go of every child. The list keeps its room for up to `kept_room`
    // children.
    pub(super) fn release_all(&mut self, holder: PackedNodeId, kept_room: usize) {
        self.release_from(holder, 0, drop);
        if self.list.capacity() > kept_room {
            self.list = SmallVec::new();
        }
    }

    // Lets go of the children from `len` on: each record that still names
    // `holder` starts over. A record leaves with its child, so a panic in
    // between leaves the rest to the next release.
    #[inline(never)]
    fn release_from(
        &mut self,
        holder: PackedNodeId,
        len: usize,
        mut dropped: impl FnMut(SharedParentData),
    ) {
        while self.list.len() > len {
            let Some(child) = self.list.last() else {
                break;
            };
            let old = child.record().release_from(holder);
            self.list.pop();
            if let Some(old) = old {
                dropped(old);
            }
        }
    }
}
