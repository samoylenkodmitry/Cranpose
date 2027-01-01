// The list of a parent's children, stored inline inside `LayoutRuntimeState`.

use std::{ops::Index, rc::Rc};

use cranpose_core::{NodeId, TypedNodes};

use super::{DeferredParentDataDrop, LayoutChildBinding};
use crate::{
    modifier::SharedParentData,
    widgets::nodes::{LayoutNode, LayoutParts},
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

#[cfg(not(target_arch = "wasm32"))]
#[cold]
#[inline(never)]
fn child_index_oob() -> ! {
    panic!("child index out of bounds")
}

// Borrowed view over a parent's bound children. Zero, one, and 3+ children
// expose a direct slice; only two-child inline parents on native targets use
// `Two`. On 32-bit `wasm32`, `Vec<Rc<LayoutParts>>` is 12 B inline inside
// `LayoutRuntimeState` and returns a single contiguous slice directly.
#[derive(Clone, Copy)]
pub(in crate::layout) enum ChildStates<'a> {
    Slice(&'a [Rc<LayoutParts>]),
    #[cfg(not(target_arch = "wasm32"))]
    Two(&'a Rc<LayoutParts>, &'a Rc<LayoutParts>),
}

impl<'a> ChildStates<'a> {
    pub(in crate::layout) const EMPTY: Self = Self::Slice(&[]);

    #[inline]
    pub(in crate::layout) fn len(self) -> usize {
        match self {
            Self::Slice(slice) => slice.len(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Two(_, _) => 2,
        }
    }

    #[inline]
    pub(in crate::layout) fn is_empty(self) -> bool {
        match self {
            Self::Slice(slice) => slice.is_empty(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Two(_, _) => false,
        }
    }

    #[inline]
    pub(in crate::layout) fn get(self, index: usize) -> Option<&'a Rc<LayoutParts>> {
        match self {
            Self::Slice(slice) => slice.get(index),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Two(first, second) => match index {
                0 => Some(first),
                1 => Some(second),
                _ => None,
            },
        }
    }

    #[inline]
    pub(in crate::layout) fn last(self) -> Option<&'a Rc<LayoutParts>> {
        match self {
            Self::Slice(slice) => slice.last(),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Two(_, second) => Some(second),
        }
    }

    #[inline]
    pub(in crate::layout) fn for_each(self, mut visit: impl FnMut(&'a Rc<LayoutParts>)) {
        match self {
            Self::Slice(slice) => {
                for child in slice {
                    visit(child);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::Two(first, second) => {
                visit(first);
                visit(second);
            }
        }
    }

    #[inline]
    pub(in crate::layout) fn at(self, index: usize) -> &'a Rc<LayoutParts> {
        match self {
            Self::Slice(slice) => &slice[index],
            #[cfg(not(target_arch = "wasm32"))]
            Self::Two(first, second) => match index {
                0 => first,
                1 => second,
                _ => child_index_oob(),
            },
        }
    }
}

impl Index<usize> for ChildStates<'_> {
    type Output = Rc<LayoutParts>;

    #[inline]
    fn index(&self, index: usize) -> &Self::Output {
        self.at(index)
    }
}

// Compact niche-packed child storage on native targets: `Inline::first` is
// non-null, so the discriminant sits in its null niche and the whole enum stays
// two pointers wide (16 B on 64-bit, 8 B on 32-bit).
#[cfg(not(target_arch = "wasm32"))]
#[expect(
    clippy::box_collection,
    reason = "Box<Vec<_>> keeps the spilled arm a single pointer so LayoutChildren stays 16 B"
)]
enum Storage {
    Inline {
        first: Rc<LayoutParts>,
        second: Option<Rc<LayoutParts>>,
    },
    EmptyOrMany(Option<Box<Vec<Rc<LayoutParts>>>>),
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for Storage {
    #[inline]
    fn default() -> Self {
        Self::EmptyOrMany(None)
    }
}

// The children of a node as its last pass bound them, in their order. Up to
// two children fit inline inside `LayoutRuntimeState` with no heap allocation;
// 3+ spill to the heap.
//
// Each child's `LayoutChildMeasureState` names its parent by `NodeId` (rather
// than a heap address), and `LayoutNode::drop` / `release_for_recycle` clear
// bound child records before the parent's `NodeId` can be reused.
#[derive(Default)]
pub(in crate::layout) struct LayoutChildren {
    #[cfg(not(target_arch = "wasm32"))]
    storage: Storage,
    #[cfg(target_arch = "wasm32")]
    list: Vec<Rc<LayoutParts>>,
}

const _: () = assert!(
    size_of::<LayoutChildren>()
        <= if cfg!(target_arch = "wasm32") {
            12
        } else {
            2 * size_of::<usize>()
        },
    "LayoutChildren stays within its inline size budget"
);

#[cfg(not(target_arch = "wasm32"))]
impl LayoutChildren {
    #[inline]
    pub(super) fn as_states(&self) -> ChildStates<'_> {
        match &self.storage {
            Storage::Inline {
                first,
                second: Some(second),
            } => ChildStates::Two(first, second),
            Storage::Inline {
                first,
                second: None,
            } => ChildStates::Slice(std::slice::from_ref(first)),
            Storage::EmptyOrMany(Some(list)) => ChildStates::Slice(list.as_slice()),
            Storage::EmptyOrMany(None) => ChildStates::EMPTY,
        }
    }

    #[inline]
    fn len(&self) -> usize {
        match &self.storage {
            Storage::Inline { second: None, .. } => 1,
            Storage::Inline {
                second: Some(_), ..
            } => 2,
            Storage::EmptyOrMany(Some(list)) => list.len(),
            Storage::EmptyOrMany(None) => 0,
        }
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        match &self.storage {
            Storage::Inline { .. } => false,
            Storage::EmptyOrMany(None) => true,
            Storage::EmptyOrMany(Some(list)) => list.is_empty(),
        }
    }

    #[inline]
    pub(super) fn reserve_for(&mut self, count: usize) {
        if count > 2 {
            self.reserve_many(count);
        }
    }

    #[cold]
    #[inline(never)]
    fn reserve_many(&mut self, count: usize) {
        match &mut self.storage {
            Storage::EmptyOrMany(Some(list)) => {
                if count > list.capacity() {
                    if list.is_empty() {
                        list.reserve_exact(count);
                    } else {
                        list.reserve(count - list.len());
                    }
                }
            }
            Storage::EmptyOrMany(None) => {
                self.storage = Storage::EmptyOrMany(Some(Box::new(Vec::with_capacity(count))));
            }
            Storage::Inline { .. } => {
                self.promote_to_many(count);
            }
        }
    }

    fn promote_to_many(&mut self, capacity: usize) {
        let prev = std::mem::take(&mut self.storage);
        let mut list = Vec::with_capacity(capacity.max(3));
        if let Storage::Inline { first, second } = prev {
            list.push(first);
            if let Some(second) = second {
                list.push(second);
            }
        }
        self.storage = Storage::EmptyOrMany(Some(Box::new(list)));
    }

    #[inline]
    fn write_inline_into_empty(&mut self, first: Rc<LayoutParts>, second: Option<Rc<LayoutParts>>) {
        let prev = std::mem::replace(&mut self.storage, Storage::Inline { first, second });
        if matches!(prev, Storage::EmptyOrMany(None)) {
            std::mem::forget(prev);
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn fill_fresh_made(
        &mut self,
        parent_id: NodeId,
        children: &[NodeId],
        nodes: &mut TypedNodes<'_, LayoutNode>,
    ) -> bool {
        match *children {
            [c0] => {
                let Some(n0) = nodes.get(c0) else {
                    return false;
                };
                if !is_fresh_plain_child(n0) {
                    return false;
                }
                let first = bind_fresh_child_node(parent_id, c0, n0);
                self.write_inline_into_empty(first, None);
                true
            }
            [c0, c1] => {
                if c0 == c1 {
                    return false;
                }
                let (Some(n0), Some(n1)) = (nodes.get(c0), nodes.get(c1)) else {
                    return false;
                };
                if !is_fresh_plain_child(n0) || !is_fresh_plain_child(n1) {
                    return false;
                }
                let first = bind_fresh_child_node(parent_id, c0, n0);
                let second = bind_fresh_child_node(parent_id, c1, n1);
                self.write_inline_into_empty(first, Some(second));
                true
            }
            _ => self.fill_fresh_made_many(parent_id, children, nodes),
        }
    }

    #[inline(never)]
    fn fill_fresh_made_many(
        &mut self,
        parent_id: NodeId,
        children: &[NodeId],
        nodes: &mut TypedNodes<'_, LayoutNode>,
    ) -> bool {
        if let Storage::EmptyOrMany(Some(list)) = &mut self.storage {
            return fill_fresh_made_vec(parent_id, children, nodes, list);
        }
        let mut list = Vec::new();
        if !fill_fresh_made_vec(parent_id, children, nodes, &mut list) {
            return false;
        }
        self.storage = Storage::EmptyOrMany(Some(Box::new(list)));
        true
    }

    // Whether the child at `position` is still bound to `child_id` under
    // `parent_id` with up-to-date parent data.
    #[inline]
    pub(super) fn is_still_bound(
        &self,
        parent_id: NodeId,
        (position, child_id): (usize, NodeId),
    ) -> bool {
        self.as_states()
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
        match &mut self.storage {
            Storage::EmptyOrMany(None) if position == 0 => {
                self.storage = Storage::Inline {
                    first: Rc::clone(parts),
                    second: None,
                };
            }
            Storage::Inline {
                second: second @ None,
                ..
            } if position == 1 => {
                *second = Some(Rc::clone(parts));
            }
            Storage::Inline { first, .. } if position == 0 && Rc::ptr_eq(first, parts) => {}
            Storage::Inline {
                second: Some(second),
                ..
            } if position == 1 && Rc::ptr_eq(second, parts) => {}
            Storage::EmptyOrMany(Some(list)) => {
                if position == list.len() {
                    list.push(Rc::clone(parts));
                } else if !Rc::ptr_eq(&list[position], parts) {
                    move_or_insert_vec(list, position, parts);
                }
            }
            _ => self.bind_slow(position, parts),
        }
        parts.bind_child((child_id, parent_id), binding, dropped_data);
    }

    #[cold]
    #[inline(never)]
    fn bind_slow(&mut self, position: usize, parts: &Rc<LayoutParts>) {
        if let Storage::Inline { first, second } = &mut self.storage
            && position == 0
        {
            if let Some(second_rc) = second
                && Rc::ptr_eq(second_rc, parts)
            {
                std::mem::swap(first, second_rc);
                return;
            }
            if second.is_none() {
                let displaced = std::mem::replace(first, Rc::clone(parts));
                *second = Some(displaced);
                return;
            }
        }
        self.promote_to_many(position + 1);
        let Storage::EmptyOrMany(Some(list)) = &mut self.storage else {
            unreachable!("promote_to_many just populated EmptyOrMany(Some)")
        };
        if position == list.len() {
            list.push(Rc::clone(parts));
        } else if !Rc::ptr_eq(&list[position], parts) {
            move_or_insert_vec(list, position, parts);
        }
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
        if len < self.len() {
            self.release_from(parent_id, len, |old| dropped_data.defer(old));
        }
    }

    // Lets go of every child. The list keeps its room for up to `kept_room`
    // children.
    pub(super) fn release_all(&mut self, parent_id: Option<NodeId>, kept_room: usize) {
        if let Some(parent_id) = parent_id {
            if !self.is_empty() {
                self.release_from(parent_id, 0, drop);
            }
        } else {
            match &mut self.storage {
                Storage::Inline { .. } => {
                    let prev = std::mem::take(&mut self.storage);
                    if let Storage::Inline { first, second } = prev {
                        drop(second);
                        drop(first);
                    }
                }
                Storage::EmptyOrMany(Some(list)) => list.clear(),
                Storage::EmptyOrMany(None) => {}
            }
        }
        if let Storage::EmptyOrMany(Some(list)) = &self.storage
            && list.capacity() > kept_room
        {
            self.storage = Storage::EmptyOrMany(None);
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
        if matches!(self.storage, Storage::Inline { .. }) && len == 0 {
            let Storage::Inline { first, second } = std::mem::take(&mut self.storage) else {
                unreachable!("checked Storage::Inline")
            };
            if let Some(child) = second {
                let old = child.record().release_from(parent_id);
                drop(child);
                if let Some(old) = old {
                    dropped(old);
                }
            }
            let old = first.record().release_from(parent_id);
            drop(first);
            if let Some(old) = old {
                dropped(old);
            }
            return;
        }
        match &mut self.storage {
            Storage::Inline { second, .. } => {
                if len <= 1
                    && let Some(child) = second.take()
                {
                    let old = child.record().release_from(parent_id);
                    drop(child);
                    if let Some(old) = old {
                        dropped(old);
                    }
                }
            }
            Storage::EmptyOrMany(Some(list)) => {
                while list.len() > len {
                    let Some(child) = list.last() else {
                        break;
                    };
                    let old = child.record().release_from(parent_id);
                    list.pop();
                    if let Some(old) = old {
                        dropped(old);
                    }
                }
            }
            Storage::EmptyOrMany(None) => {}
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl LayoutChildren {
    #[inline]
    pub(super) fn as_states(&self) -> ChildStates<'_> {
        ChildStates::Slice(&self.list)
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.list.is_empty()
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

    fn fill_fresh_made(
        &mut self,
        parent_id: NodeId,
        children: &[NodeId],
        nodes: &mut TypedNodes<'_, LayoutNode>,
    ) -> bool {
        fill_fresh_made_vec(parent_id, children, nodes, &mut self.list)
    }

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

    pub(super) fn release_all(&mut self, parent_id: Option<NodeId>, kept_room: usize) {
        if let Some(parent_id) = parent_id {
            if !self.list.is_empty() {
                self.release_from(parent_id, 0, drop);
            }
        } else {
            self.list.clear();
        }
        if self.list.capacity() > kept_room {
            self.list = Vec::new();
        }
    }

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

#[inline]
fn is_fresh_plain_child(node: &LayoutNode) -> bool {
    !node.has_rare_modifier_state() && node.layout_parts().record().is_unbound_fresh()
}

#[cfg_attr(not(target_arch = "wasm32"), inline(always))]
#[cfg_attr(target_arch = "wasm32", inline)]
#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(
        clippy::inline_always,
        reason = "inlines 4-line child bind into two-child fill_fresh_made hot path"
    )
)]
fn bind_fresh_child_node(
    parent_id: NodeId,
    child_id: NodeId,
    node: &LayoutNode,
) -> Rc<LayoutParts> {
    let parts = node.layout_parts();
    parts.bind_fresh_layout_child(child_id, parent_id);
    Rc::clone(parts)
}

#[cold]
#[inline(never)]
fn rollback_fresh_made(out: &mut Vec<Rc<LayoutParts>>) {
    for parts in out.iter() {
        parts.reset_fresh_unbound();
    }
    out.clear();
}

fn fill_fresh_made_vec(
    parent_id: NodeId,
    children: &[NodeId],
    nodes: &mut TypedNodes<'_, LayoutNode>,
    out: &mut Vec<Rc<LayoutParts>>,
) -> bool {
    let all_fresh = children
        .iter()
        .all(|&child_id| nodes.get(child_id).is_some_and(is_fresh_plain_child));
    if !all_fresh {
        return false;
    }
    out.reserve_exact(children.len());
    // A child that stands twice in the list is no longer fresh at its second
    // place.
    for &child_id in children {
        let Some(node) = nodes.get(child_id) else {
            rollback_fresh_made(out);
            return false;
        };
        if !is_fresh_plain_child(node) {
            rollback_fresh_made(out);
            return false;
        }
        out.push(bind_fresh_child_node(parent_id, child_id, node));
    }
    true
}

// Binds freshly mounted child `LayoutParts` directly into an empty child list
// during `join_made_children`, avoiding the layout-time applier sync walk.
#[inline]
pub(in crate::layout) fn bind_fresh_made_children_in(
    slot: &mut LayoutChildren,
    parent_id: NodeId,
    children: &[NodeId],
    nodes: &mut TypedNodes<'_, LayoutNode>,
) -> bool {
    if !slot.is_empty() || children.is_empty() {
        return false;
    }
    slot.fill_fresh_made(parent_id, children, nodes)
}

// Puts `parts`, a child's, at `position`: from further on, where the child
// was, or as a new entry.
#[cfg(not(target_arch = "wasm32"))]
#[inline(never)]
fn move_or_insert_vec(list: &mut Vec<Rc<LayoutParts>>, position: usize, parts: &Rc<LayoutParts>) {
    let from = match list[position..]
        .iter()
        .position(|child| Rc::ptr_eq(child, parts))
    {
        Some(offset) => position + offset,
        None => {
            list.push(Rc::clone(parts));
            list.len() - 1
        }
    };
    list.swap(position, from);
}
