use std::cell::{Cell, RefCell};

use smallvec::SmallVec;

use crate::{Command, Composer, DirtyBubble, NodeId, collections::map::HashMap};

const MAX_INLINE_DIRTY_BUBBLES: usize = 8;

#[derive(Default)]
enum DirtyBubbleEntries {
    #[default]
    Empty,
    Small(SmallVec<[(NodeId, u8); MAX_INLINE_DIRTY_BUBBLES]>),
    Large(HashMap<NodeId, u8>),
}

// Tracks `(node_id, bubble_bits)` already queued in the current compose batch
// since the last structural command or flush so repeated property/layout updates
// on the same node queue one `BubbleDirty` command.
#[derive(Default)]
pub(crate) struct DirtyBubbleSeen {
    non_empty: Cell<bool>,
    entries: RefCell<DirtyBubbleEntries>,
}

impl DirtyBubbleSeen {
    #[inline]
    pub(crate) fn clear(&self) {
        if self.non_empty.replace(false) {
            self.clear_non_empty();
        }
    }

    pub(crate) fn clear_mut(&mut self) {
        if self.non_empty.replace(false) {
            match self.entries.get_mut() {
                DirtyBubbleEntries::Empty => {}
                DirtyBubbleEntries::Small(entries) => entries.clear(),
                DirtyBubbleEntries::Large(entries) => entries.clear(),
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn clear_non_empty(&self) {
        match &mut *self.entries.borrow_mut() {
            DirtyBubbleEntries::Empty => {}
            DirtyBubbleEntries::Small(entries) => entries.clear(),
            DirtyBubbleEntries::Large(entries) => entries.clear(),
        }
    }

    pub(crate) fn record(&self, node_id: NodeId, bubble: DirtyBubble) -> bool {
        let bits = bubble.bits();
        if bits == 0 {
            return false;
        }
        self.non_empty.set(true);
        let mut entries = self.entries.borrow_mut();
        match &mut *entries {
            DirtyBubbleEntries::Empty => {
                let mut small = SmallVec::new();
                small.push((node_id, bits));
                *entries = DirtyBubbleEntries::Small(small);
                true
            }
            DirtyBubbleEntries::Small(small) => {
                for (id, seen) in small.iter_mut() {
                    if *id == node_id {
                        let next = *seen | bits;
                        let changed = next != *seen;
                        *seen = next;
                        return changed;
                    }
                }
                if small.len() < MAX_INLINE_DIRTY_BUBBLES {
                    small.push((node_id, bits));
                    return true;
                }
                let mut large =
                    HashMap::with_capacity_and_hasher(small.len() + 1, Default::default());
                for &(id, seen) in small.iter() {
                    large.insert(id, seen);
                }
                large.insert(node_id, bits);
                *entries = DirtyBubbleEntries::Large(large);
                true
            }
            DirtyBubbleEntries::Large(large) => {
                let seen = large.entry(node_id).or_insert(0);
                let next = *seen | bits;
                let changed = next != *seen;
                *seen = next;
                changed
            }
        }
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl Composer {
    pub(crate) fn queue_dirty_bubble(&self, node_id: NodeId, bubble: DirtyBubble) {
        if self.core.dirty_bubbles.record(node_id, bubble) {
            self.queue_command(Command::BubbleDirty { node_id, bubble });
        }
    }
}
