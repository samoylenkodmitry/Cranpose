// The buffers that insert runs park records in, and the spare ones a thread
// keeps for its next runs: up to two small ones, and a long one only while
// runs park long tails, earlier in the frame or in the frame before. Long
// runs in one frame and in consecutive frames reuse one buffer, and a long
// run that happens once lets its buffer go at once.

use std::cell::Cell;

use super::{
    super::{GroupKey, GroupRecord, NodeRecord},
    metadata::StaleGroupIndexes,
};
use crate::{AnchorId, collections::map::HashSet};

// The most records a small spare buffer has room for. A tail with more
// groups or remembered values takes the long spare, and a buffer that grew
// past it waits as the long spare.
const SPARE_PARKED_TAIL_CAPACITY: usize = 1024;

#[derive(Default)]
pub(in crate::slot) struct ParkedTailStorage {
    pub(super) groups: Vec<GroupRecord>,
    pub(super) nodes: Vec<NodeRecord>,
    pub(super) payload_order: Vec<u32>,
    pub(super) sibling_keys: HashSet<GroupKey>,
    // Active run state (cleared on recycle); stored inside the boxed storage so
    // `SlotTable::insert_run` stays 16 bytes inline.
    pub(super) group_cursor: usize,
    pub(super) node_cursor: usize,
    pub(super) payload_cursor: usize,
    pub(super) group_start: usize,
    pub(super) node_start: usize,
    pub(super) payload_start: usize,
    pub(super) stale: StaleGroupIndexes,
    pub(super) sibling_keys_parent: Option<AnchorId>,
    // Up to two small spares chain here in a single Cell of `SpareTails`.
    next: Option<Box<Self>>,
}

impl ParkedTailStorage {
    fn is_small_for_reuse(&self) -> bool {
        self.groups.capacity() <= SPARE_PARKED_TAIL_CAPACITY
            && self.nodes.capacity() <= SPARE_PARKED_TAIL_CAPACITY
            && self.payload_order.capacity() <= SPARE_PARKED_TAIL_CAPACITY
            && self.sibling_keys.capacity() <= SPARE_PARKED_TAIL_CAPACITY * 2
    }
}

// Which of the last two frames of the thread parked a long tail: the current
// one so far, and the one before it. The thread's cells hold it, which a
// frame end reads with no lookup of the runtime state.
#[derive(Clone, Copy)]
pub(crate) struct LongTailFrames(u8);

impl LongTailFrames {
    const THIS_FRAME: u8 = 1;
    const FRAME_BEFORE: u8 = 2;
    pub(crate) const NONE: Self = Self(0);

    fn with_this_frame(self) -> Self {
        Self(self.0 | Self::THIS_FRAME)
    }

    fn has_frame_before(self) -> bool {
        self.0 & Self::FRAME_BEFORE != 0
    }

    fn is_empty(self) -> bool {
        self.0 == 0
    }

    // A frame ends: it becomes the frame before the next one.
    fn next_frame(self) -> Self {
        Self((self.0 << 1) & (Self::THIS_FRAME | Self::FRAME_BEFORE))
    }
}

fn long_tail_frames() -> LongTailFrames {
    crate::thread_state::cells(|cells| cells.long_tails.get())
}

fn set_long_tail_frames(frames: LongTailFrames) {
    crate::thread_state::cells(|cells| cells.long_tails.set(frames));
}

// The spare buffers of a thread's insert runs.
pub(crate) struct SpareTails {
    // Up to two small spares, chained through `next`.
    chain: Cell<Option<Box<ParkedTailStorage>>>,
    long: Cell<Option<Box<ParkedTailStorage>>>,
}

impl SpareTails {
    pub(crate) const fn new() -> Self {
        Self {
            chain: Cell::new(None),
            long: Cell::new(None),
        }
    }

    // A buffer for a tail whose groups or remembered values number
    // `tail_len`: the long spare for a long tail, else a small one.
    pub(super) fn take(&self, tail_len: usize) -> Option<Box<ParkedTailStorage>> {
        if tail_len > SPARE_PARKED_TAIL_CAPACITY
            && let Some(long) = self.long.take()
        {
            return Some(long);
        }
        let mut head = self.chain.take()?;
        self.chain.set(head.next.take());
        Some(head)
    }

    // A run gives its buffer back, which putting its records back left
    // empty. A small buffer waits for the next run while fewer than two
    // wait.
    pub(super) fn give_back(&self, mut storage: Box<ParkedTailStorage>) {
        if !storage.is_small_for_reuse() {
            self.give_back_long(storage);
            return;
        }
        let head = self.chain.take();
        if head.as_ref().is_none_or(|first| first.next.is_none()) {
            storage.next = head;
            self.chain.set(Some(storage));
        } else {
            self.chain.set(head);
        }
    }

    // A buffer that a long tail grew waits only after an earlier long tail of
    // the frame or of the frame before.
    #[cold]
    #[inline(never)]
    fn give_back_long(&self, storage: Box<ParkedTailStorage>) {
        let frames = long_tail_frames();
        if !frames.is_empty() {
            self.long.set(Some(storage));
        }
        set_long_tail_frames(frames.with_this_frame());
    }

    // A frame of an applier ends.
    #[inline]
    pub(crate) fn end_frame() {
        if !long_tail_frames().is_empty() {
            Self::end_long_tail_frame();
        }
    }

    // After a frame that parked no long tail, the long spare leaves.
    #[cold]
    #[inline(never)]
    fn end_long_tail_frame() {
        let frames = long_tail_frames().next_frame();
        set_long_tail_frames(frames);
        if !frames.has_frame_before() {
            crate::thread_state::try_runtimes(|state| state.spare_tails.long.take());
        }
    }

    pub(crate) fn swap(&self, other: &Self) {
        self.chain.swap(&other.chain);
        self.long.swap(&other.long);
    }
}
