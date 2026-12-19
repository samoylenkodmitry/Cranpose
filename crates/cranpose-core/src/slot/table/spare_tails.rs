// The buffers that insert runs park records in, and the spare ones a thread
// keeps for its next runs: up to two small ones, and a long one only while
// runs park long tails, earlier in the frame or in the frame before. Long
// runs in one frame and in consecutive frames reuse one buffer, and a long
// run that happens once lets its buffer go at once.

use std::{
    cell::Cell,
    sync::atomic::{AtomicU32, Ordering},
};

use super::super::{GroupRecord, NodeRecord};

// The most records a small spare buffer has room for; a longer tail is a
// long one.
const SPARE_PARKED_TAIL_CAPACITY: usize = 1024;

// The threads whose last two frames parked a long tail: while there is none,
// a frame end looks no further.
static LONG_TAIL_THREADS: AtomicU32 = AtomicU32::new(0);

#[derive(Default)]
pub(super) struct ParkedTailStorage {
    pub(super) groups: Vec<GroupRecord>,
    pub(super) nodes: Vec<NodeRecord>,
    pub(super) payload_order: Vec<u32>,
    // Up to two small spares chain here in a single Cell of `SpareTails`.
    next: Option<Box<Self>>,
}

impl ParkedTailStorage {
    // The records of the longest parked list.
    pub(super) fn len(&self) -> usize {
        self.groups
            .len()
            .max(self.nodes.len())
            .max(self.payload_order.len())
    }

    fn is_small_for_reuse(&self) -> bool {
        self.groups.capacity() <= SPARE_PARKED_TAIL_CAPACITY
            && self.nodes.capacity() <= SPARE_PARKED_TAIL_CAPACITY
            && self.payload_order.capacity() <= SPARE_PARKED_TAIL_CAPACITY
    }
}

// Which of the last two frames parked a tail longer than a small buffer has
// room for: the current one so far, and the one before it.
#[derive(Clone, Copy)]
struct LongTailFrames(u8);

impl LongTailFrames {
    const THIS_FRAME: u8 = 1;
    const FRAME_BEFORE: u8 = 2;

    fn with_this_frame(self) -> Self {
        Self(self.0 | Self::THIS_FRAME)
    }

    fn has_frame_before(self) -> bool {
        self.0 & Self::FRAME_BEFORE != 0
    }

    const fn none() -> Self {
        Self(0)
    }

    fn is_empty(self) -> bool {
        self.0 == 0
    }

    // A frame ends: it becomes the frame before the next one.
    fn next_frame(self) -> Self {
        Self((self.0 << 1) & (Self::THIS_FRAME | Self::FRAME_BEFORE))
    }
}

// The spare buffers of a thread's insert runs.
pub(crate) struct SpareTails {
    // Up to two small spares, chained through `next`.
    chain: Cell<Option<Box<ParkedTailStorage>>>,
    long: Cell<Option<Box<ParkedTailStorage>>>,
    long_tails: Cell<LongTailFrames>,
}

impl SpareTails {
    pub(crate) const fn new() -> Self {
        Self {
            chain: Cell::new(None),
            long: Cell::new(None),
            long_tails: Cell::new(LongTailFrames::none()),
        }
    }

    // A buffer for a tail of `tail_len` records: the long spare for a long
    // tail, else a small one.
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

    // A run that parked `tail_len` records gives its buffer back. A small
    // buffer waits for the next run while fewer than two wait; a longer one
    // only when an earlier run of the frame or the frame before parked a
    // long tail too.
    pub(super) fn give_back(&self, mut storage: Box<ParkedTailStorage>, tail_len: usize) {
        let long_tails = self.long_tails.get();
        if tail_len > SPARE_PARKED_TAIL_CAPACITY {
            if long_tails.is_empty() {
                LONG_TAIL_THREADS.fetch_add(1, Ordering::Relaxed);
            }
            self.long_tails.set(long_tails.with_this_frame());
        }
        storage.groups.clear();
        storage.nodes.clear();
        storage.payload_order.clear();
        if !storage.is_small_for_reuse() {
            if !long_tails.is_empty() {
                self.long.set(Some(storage));
            }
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

    // A frame of an applier ends.
    #[inline]
    pub(crate) fn end_frame() {
        if LONG_TAIL_THREADS.load(Ordering::Relaxed) != 0 {
            Self::end_thread_frame();
        }
    }

    #[cold]
    #[inline(never)]
    fn end_thread_frame() {
        crate::thread_state::try_runtimes(|state| state.spare_tails.age());
    }

    // After a frame that parked no long tail, the long spare leaves.
    fn age(&self) {
        if self.long_tails.get().is_empty() {
            return;
        }
        let long_tails = self.long_tails.get().next_frame();
        self.long_tails.set(long_tails);
        if long_tails.has_frame_before() {
            return;
        }
        LONG_TAIL_THREADS.fetch_sub(1, Ordering::Relaxed);
        self.long.take();
    }

    pub(crate) fn swap(&self, other: &Self) {
        self.chain.swap(&other.chain);
        self.long.swap(&other.long);
        self.long_tails.swap(&other.long_tails);
    }
}

impl Drop for SpareTails {
    fn drop(&mut self) {
        if !self.long_tails.get().is_empty() {
            LONG_TAIL_THREADS.fetch_sub(1, Ordering::Relaxed);
        }
    }
}
