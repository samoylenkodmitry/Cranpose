//! Compact inline storage for a layout node's direct children.

use std::{fmt, iter::FusedIterator};

use cranpose_core::NodeId;
use smallvec::SmallVec;

#[cold]
#[inline(never)]
fn child_id_overflow() -> ! {
    panic!("child node id exceeds 32-bit packed range")
}

#[inline]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the branch bounds id.0 to 32-bit u32 range"
)]
fn pack_child(id: NodeId) -> u32 {
    if id.0 <= u32::MAX as usize {
        id.0 as u32
    } else {
        child_id_overflow()
    }
}

#[inline]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the combined OR check bounds both ids to 32-bit u32 range"
)]
fn pack_two_children(a: NodeId, b: NodeId) -> [u32; 2] {
    if (a.0 | b.0) <= u32::MAX as usize {
        [a.0 as u32, b.0 as u32]
    } else {
        child_id_overflow()
    }
}

#[inline]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the combined OR check bounds all three ids to 32-bit u32 range"
)]
fn pack_three_children(a: NodeId, b: NodeId, c: NodeId) -> [u32; 3] {
    if (a.0 | b.0 | c.0) <= u32::MAX as usize {
        [a.0 as u32, b.0 as u32, c.0 as u32]
    } else {
        child_id_overflow()
    }
}

#[inline]
fn unpack_child(raw: u32) -> NodeId {
    NodeId(raw as usize)
}

/// Iterator over a [`LayoutNode`](super::LayoutNode)'s direct child node IDs.
#[derive(Clone, Debug)]
pub struct ChildIdIter<'a>(std::slice::Iter<'a, u32>);

impl Iterator for ChildIdIter<'_> {
    type Item = NodeId;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().copied().map(unpack_child)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }

    #[inline]
    fn count(self) -> usize {
        self.0.len()
    }

    #[inline]
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        self.0.nth(n).copied().map(unpack_child)
    }
}

impl DoubleEndedIterator for ChildIdIter<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().copied().map(unpack_child)
    }
}

impl ExactSizeIterator for ChildIdIter<'_> {
    #[inline]
    fn len(&self) -> usize {
        self.0.len()
    }
}

impl FusedIterator for ChildIdIter<'_> {}

/// Borrowed view of a [`LayoutNode`](super::LayoutNode)'s direct child node IDs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ChildIds<'a>(&'a [u32]);

impl<'a> ChildIds<'a> {
    /// Number of direct children.
    #[inline]
    pub fn len(self) -> usize {
        self.0.len()
    }

    /// Whether the node has no direct children.
    #[inline]
    pub fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    /// Child at `index`, if present.
    #[inline]
    pub fn get(self, index: usize) -> Option<NodeId> {
        self.0.get(index).copied().map(unpack_child)
    }

    /// First direct child, if present.
    #[inline]
    pub fn first(self) -> Option<NodeId> {
        self.0.first().copied().map(unpack_child)
    }

    /// Last direct child, if present.
    #[inline]
    pub fn last(self) -> Option<NodeId> {
        self.0.last().copied().map(unpack_child)
    }

    /// Whether `child` is listed among the direct children.
    #[inline]
    pub fn contains(self, child: NodeId) -> bool {
        u32::try_from(child.0).is_ok_and(|raw| self.0.contains(&raw))
    }

    /// Iterator over the direct child node IDs in insertion order.
    #[inline]
    pub fn iter(self) -> ChildIdIter<'a> {
        ChildIdIter(self.0.iter())
    }

    /// Copies the direct child node IDs into a newly allocated vector.
    pub fn to_vec(self) -> Vec<NodeId> {
        let mut out = Vec::with_capacity(self.0.len());
        out.extend(self.iter());
        out
    }
}

impl<'a> IntoIterator for ChildIds<'a> {
    type Item = NodeId;
    type IntoIter = ChildIdIter<'a>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Debug for ChildIds<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq<[NodeId]> for ChildIds<'_> {
    fn eq(&self, other: &[NodeId]) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter().copied())
    }
}

// Up to three 32-bit child IDs sit inline in 16 B (vs 24 B for
// `SmallVec<[NodeId; 2]>`), dropping `LayoutNode` from 128 B to 120 B and
// keeping 3-child containers inline without a heap allocation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum NodeChildren {
    #[default]
    Empty,
    One(u32),
    Two([u32; 2]),
    Three([u32; 3]),
    #[expect(
        clippy::box_collection,
        reason = "keeps NodeChildren at 16 B so LayoutNode stays 120 B"
    )]
    Many(Box<Vec<u32>>),
}

const _: () = assert!(
    size_of::<NodeChildren>() <= 16,
    "NodeChildren stays at most 16 B"
);

impl NodeChildren {
    #[inline]
    fn as_raw(&self) -> &[u32] {
        match self {
            Self::Empty => &[],
            Self::One(id) => std::slice::from_ref(id),
            Self::Two(ids) => ids,
            Self::Three(ids) => ids,
            Self::Many(ids) => ids,
        }
    }

    #[inline]
    pub(crate) fn ids(&self) -> ChildIds<'_> {
        ChildIds(self.as_raw())
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.as_raw().len()
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.as_raw().is_empty()
    }

    #[inline]
    pub(crate) fn contains(&self, child: NodeId) -> bool {
        self.ids().contains(child)
    }

    #[inline]
    pub(crate) fn iter(&self) -> ChildIdIter<'_> {
        self.ids().iter()
    }

    #[inline]
    pub(crate) fn capacity(&self) -> usize {
        match self {
            Self::Empty | Self::One(_) | Self::Two(_) | Self::Three(_) => 3,
            Self::Many(ids) => ids.capacity(),
        }
    }

    #[inline]
    pub(crate) fn extend_into(&self, out: &mut Vec<NodeId>) {
        let raw = self.as_raw();
        out.reserve(raw.len());
        out.extend(raw.iter().copied().map(unpack_child));
    }

    #[inline]
    pub(crate) fn extend_into_smallvec(&self, out: &mut SmallVec<[NodeId; 8]>) {
        let raw = self.as_raw();
        out.reserve(raw.len());
        out.extend(raw.iter().copied().map(unpack_child));
    }

    pub(crate) fn push(&mut self, child: NodeId) {
        let raw = pack_child(child);
        match self {
            Self::Empty => *self = Self::One(raw),
            Self::One(a) => *self = Self::Two([*a, raw]),
            Self::Two([a, b]) => *self = Self::Three([*a, *b, raw]),
            Self::Three([a, b, c]) => {
                *self = Self::Many(Box::new(vec![*a, *b, *c, raw]));
            }
            Self::Many(ids) => ids.push(raw),
        }
    }

    pub(crate) fn insert(&mut self, index: usize, child: NodeId) {
        let raw = pack_child(child);
        match self {
            Self::Empty => {
                assert!(index == 0, "child insert index out of bounds");
                *self = Self::One(raw);
            }
            Self::One(a) => match index {
                0 => *self = Self::Two([raw, *a]),
                1 => *self = Self::Two([*a, raw]),
                _ => panic!("child insert index out of bounds"),
            },
            Self::Two([a, b]) => match index {
                0 => *self = Self::Three([raw, *a, *b]),
                1 => *self = Self::Three([*a, raw, *b]),
                2 => *self = Self::Three([*a, *b, raw]),
                _ => panic!("child insert index out of bounds"),
            },
            Self::Three([a, b, c]) => {
                let mut vec = Vec::with_capacity(4);
                vec.extend_from_slice(&[*a, *b, *c]);
                vec.insert(index, raw);
                *self = Self::Many(Box::new(vec));
            }
            Self::Many(ids) => ids.insert(index, raw),
        }
    }

    pub(crate) fn remove(&mut self, index: usize) -> NodeId {
        let raw = match self {
            Self::Empty => panic!("child remove index out of bounds"),
            Self::One(a) => {
                assert!(index == 0, "child remove index out of bounds");
                let removed = *a;
                *self = Self::Empty;
                removed
            }
            Self::Two([a, b]) => match index {
                0 => {
                    let removed = *a;
                    *self = Self::One(*b);
                    removed
                }
                1 => {
                    let removed = *b;
                    *self = Self::One(*a);
                    removed
                }
                _ => panic!("child remove index out of bounds"),
            },
            Self::Three([a, b, c]) => match index {
                0 => {
                    let removed = *a;
                    *self = Self::Two([*b, *c]);
                    removed
                }
                1 => {
                    let removed = *b;
                    *self = Self::Two([*a, *c]);
                    removed
                }
                2 => {
                    let removed = *c;
                    *self = Self::Two([*a, *b]);
                    removed
                }
                _ => panic!("child remove index out of bounds"),
            },
            Self::Many(ids) => ids.remove(index),
        };
        unpack_child(raw)
    }

    pub(crate) fn clear(&mut self) {
        match self {
            Self::Many(ids) => ids.clear(),
            _ => *self = Self::Empty,
        }
    }

    #[inline]
    pub(crate) fn set_fresh_from_slice(&mut self, children: &[NodeId]) {
        if matches!(self, Self::Empty) {
            let next = match children {
                [] => return,
                &[a] => Self::One(pack_child(a)),
                &[a, b] => Self::Two(pack_two_children(a, b)),
                &[a, b, c] => Self::Three(pack_three_children(a, b, c)),
                _ => {
                    self.set_fresh_from_slice_slow(children);
                    return;
                }
            };
            std::mem::forget(std::mem::replace(self, next));
            return;
        }
        self.set_fresh_from_slice_slow(children);
    }

    #[cold]
    #[inline(never)]
    fn set_fresh_from_slice_slow(&mut self, children: &[NodeId]) {
        if matches!(self, Self::Empty) {
            let next = Self::Many(Box::new(children.iter().copied().map(pack_child).collect()));
            std::mem::forget(std::mem::replace(self, next));
            return;
        }
        self.replace_from_slice(children);
    }

    pub(crate) fn replace_from_slice(&mut self, children: &[NodeId]) {
        if let Self::Many(ids) = self {
            ids.clear();
            ids.reserve(children.len());
            ids.extend(children.iter().copied().map(pack_child));
            return;
        }
        let next = match children {
            [] => Self::Empty,
            &[a] => Self::One(pack_child(a)),
            &[a, b] => Self::Two([pack_child(a), pack_child(b)]),
            &[a, b, c] => Self::Three([pack_child(a), pack_child(b), pack_child(c)]),
            many => Self::Many(Box::new(many.iter().copied().map(pack_child).collect())),
        };
        match std::mem::replace(self, next) {
            Self::Empty | Self::One(_) | Self::Two(_) | Self::Three(_) => {}
            Self::Many(ids) => drop(ids),
        }
    }

    pub(crate) fn shrink_to_fit(&mut self) {
        let Self::Many(ids) = self else {
            return;
        };
        match ids.as_slice() {
            [] => *self = Self::Empty,
            [a] => *self = Self::One(*a),
            [a, b] => *self = Self::Two([*a, *b]),
            [a, b, c] => *self = Self::Three([*a, *b, *c]),
            _ => ids.shrink_to_fit(),
        }
    }
}

impl<'a> IntoIterator for &'a NodeChildren {
    type Item = NodeId;
    type IntoIter = ChildIdIter<'a>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl Extend<NodeId> for NodeChildren {
    fn extend<I: IntoIterator<Item = NodeId>>(&mut self, iter: I) {
        for child in iter {
            self.push(child);
        }
    }
}
