//! A small value for each applier node, kept in the applier's dense node
//! order: one walk over the tree reads and sets a node's mark with the array
//! read that finds its storage, where a hash set hashed the id and probed its
//! groups.

use crate::{MemoryApplier, NodeId, collections::map::HashMap, memory_applier::DenseSlot};

/// Marks on the nodes of one [`MemoryApplier`], for one walk over its tree.
///
/// A mark is a byte; an unmarked node reads `0`. Marks stay until
/// [`NodeMarks::reset`], and only a walk that leaves the applier's tree as it
/// is may keep them: a node stored again in another place loses its mark.
///
/// ```
/// use cranpose_core::{MemoryApplier, NodeId, NodeMarks};
///
/// let applier = MemoryApplier::new();
/// let mut marks = NodeMarks::default();
/// marks.reset(&applier);
/// assert_eq!(marks.get(&applier, NodeId(7)), 0);
/// marks.set(&applier, NodeId(7), 2);
/// assert_eq!(marks.get(&applier, NodeId(7)), 2);
/// ```
#[derive(Clone, Default)]
pub struct NodeMarks {
    dense: Vec<u8>,
    marked: MarkedSlots,
    elsewhere: HashMap<NodeId, u8>,
}

// A reset clears the slots it listed while they are at most one in this many
// of all, and at most `MAX_LISTED`; past that, it clears every slot, and the
// list keeps no more room than that for a walk that marked most nodes.
const LISTED_SHARE: usize = 32;
const MAX_LISTED: usize = 2048;
// Below this many slots a walk lists none and a reset clears every slot: a
// walk of a busy frame marks a large share of such an applier's nodes, and
// its notes cost more than the clear.
const MIN_LISTED: usize = 16_384;

// The dense slots given a mark since the last reset, while `room` is not 0: a
// reset clears those alone, so its work follows the marks a walk set, not the
// applier's node count. A `room` of 0, set by a reset of a small applier or by
// a walk that marks more than `room` slots, makes the reset clear every slot.
#[derive(Clone, Default)]
struct MarkedSlots {
    slots: Vec<usize>,
    room: usize,
}

impl MarkedSlots {
    #[inline]
    fn note(&mut self, slot: usize) {
        if self.slots.len() < self.room {
            self.slots.push(slot);
        } else {
            self.room = 0;
        }
    }

    fn clear(&mut self, dense: &mut [u8]) {
        if self.room == 0 {
            dense.fill(0);
        } else {
            for &slot in &self.slots {
                dense[slot] = 0;
            }
        }
        self.slots.clear();
    }
}

impl NodeMarks {
    /// Unmarks every node, with room for every node `applier` holds now.
    pub fn reset(&mut self, applier: &MemoryApplier) {
        self.marked.clear(&mut self.dense);
        let nodes = applier.state.stable_index.low_len();
        if self.dense.len() < nodes {
            self.dense.resize(nodes, 0);
        }
        self.marked.room = if self.dense.len() < MIN_LISTED {
            0
        } else {
            (self.dense.len() / LISTED_SHARE).min(MAX_LISTED)
        };
        // A clear writes every control byte of the map, even of an empty one.
        if !self.elsewhere.is_empty() {
            self.elsewhere.clear();
        }
    }

    /// The mark of `id`: `0` while it has none.
    #[inline]
    pub fn get(&self, applier: &MemoryApplier, id: NodeId) -> u8 {
        self.mark_at(MarkPlace::of(applier, id))
    }

    /// Adds the bits of `mark` to `id`'s mark, finding its storage once,
    /// and returns the mark it had.
    ///
    /// ```
    /// use cranpose_core::{MemoryApplier, NodeId, NodeMarks};
    ///
    /// let applier = MemoryApplier::new();
    /// let mut marks = NodeMarks::default();
    /// marks.reset(&applier);
    /// assert_eq!(marks.add(&applier, NodeId(7), 1), 0);
    /// assert_eq!(marks.add(&applier, NodeId(7), 2), 1);
    /// assert_eq!(marks.get(&applier, NodeId(7)), 3);
    /// ```
    #[inline]
    pub fn add(&mut self, applier: &MemoryApplier, id: NodeId, mark: u8) -> u8 {
        let entry = self.entry_at(MarkPlace::of(applier, id));
        let had = *entry;
        *entry |= mark;
        had
    }

    /// Adds the bits of `mark` to `id`'s mark and those of `ancestor_mark`
    /// to the mark of each node above it, from its parent up to the first
    /// that had them. Each node's storage is found once.
    pub fn add_with_ancestors(
        &mut self,
        applier: &MemoryApplier,
        id: NodeId,
        mark: u8,
        ancestor_mark: u8,
    ) {
        let mut place = MarkPlace::of(applier, id);
        *self.entry_at(place) |= mark;
        while let Some(parent) = applier.parent_at(place) {
            place = MarkPlace::of(applier, parent);
            let entry = self.entry_at(place);
            let had = *entry;
            *entry |= ancestor_mark;
            if had & ancestor_mark == ancestor_mark {
                break;
            }
        }
    }

    /// Marks `id` with `mark`.
    #[inline]
    pub fn set(&mut self, applier: &MemoryApplier, id: NodeId, mark: u8) {
        *self.entry_at(MarkPlace::of(applier, id)) = mark;
    }

    #[inline]
    pub(crate) fn mark_at(&self, place: MarkPlace) -> u8 {
        match place {
            MarkPlace::Dense { index, .. } => self.dense.get(index).copied().unwrap_or(0),
            MarkPlace::Elsewhere(id) => self.elsewhere.get(&id).copied().unwrap_or(0),
        }
    }

    #[inline]
    pub(crate) fn entry_at(&mut self, place: MarkPlace) -> &mut u8 {
        match place {
            MarkPlace::Dense { index, .. } if index < self.dense.len() => {
                let entry = &mut self.dense[index];
                if self.marked.room != 0 && *entry == 0 {
                    self.marked.note(index);
                }
                entry
            }
            _ => self.grown_entry_at(place),
        }
    }

    // The entry of a node stored past the room `reset` made, or kept apart.
    #[cold]
    #[inline(never)]
    fn grown_entry_at(&mut self, place: MarkPlace) -> &mut u8 {
        match place {
            MarkPlace::Dense { index, .. } => {
                self.dense.resize(index + 1, 0);
                self.marked.note(index);
                &mut self.dense[index]
            }
            MarkPlace::Elsewhere(id) => self.elsewhere.entry(id).or_insert(0),
        }
    }
}

// Where a node's mark is kept, and its slab location in the applier: the
// node's low-array index + `DenseSlot`, or its id for a node kept apart.
#[derive(Clone, Copy)]
pub(crate) enum MarkPlace {
    Dense { index: usize, slot: DenseSlot },
    Elsewhere(NodeId),
}

impl MarkPlace {
    #[inline]
    pub(crate) fn of(applier: &MemoryApplier, id: NodeId) -> Self {
        match applier.state.stable_index.low_slot_and_index(id) {
            Some((slot, index)) if slot.is_live() => Self::Dense { index, slot },
            _ => Self::Elsewhere(id),
        }
    }
}
