// A group that did not exist enters the table before other groups: every
// record its body inserts moves every record after it. Once the body has
// inserted `PARK_AFTER_INSERTS` records, the records after the new subtree
// wait aside, each later record lands at the end of the table's vectors, and
// the end of the new group puts the waiting records back with one pass over
// their groups.

use super::{
    super::{
        GroupRecord, NodeRecord, checked_usize_to_i64,
        segments::{GroupSegment, NodeSegment, PayloadSegment, shift_group_segment_starts_from},
    },
    SlotTable,
    metadata::StaleGroupIndexes,
};
use crate::AnchorId;

// Parking the records after a new subtree and putting them back costs about
// as much as ten inserts that move them, on a table that fits in the caches.
// A subtree with no more inserts than this, such as a typical list row,
// keeps them in place and pays nothing more than before.
const PARK_AFTER_INSERTS: u32 = 16;

// The most records a spare tail buffer keeps room for past the end of a
// frame in which no run used it: a buffer that grew for a long tail holds its
// memory on this thread only while runs keep parking tails in it.
const SPARE_PARKED_TAIL_CAPACITY: usize = 1024;

#[derive(Default)]
pub(crate) struct ParkedTailStorage {
    groups: Vec<GroupRecord>,
    nodes: Vec<NodeRecord>,
    payload_order: Vec<u32>,
    // Whether a run parked a tail in the buffer since the last frame ended.
    used: bool,
    // Up to two spare tails chain here in a single Cell on the thread state.
    next: Option<Box<Self>>,
}

impl ParkedTailStorage {
    fn is_small_for_reuse(&self) -> bool {
        self.groups.capacity() <= SPARE_PARKED_TAIL_CAPACITY
            && self.nodes.capacity() <= SPARE_PARKED_TAIL_CAPACITY
            && self.payload_order.capacity() <= SPARE_PARKED_TAIL_CAPACITY
    }
}

// A frame ends: a spare tail buffer larger than a small one leaves unless a
// run parked a tail in it during the frame. A long run that ended holds no
// memory past the frame after it; a tail parked every frame keeps its room.
pub(crate) fn end_parked_tail_frame() {
    crate::thread_state::try_runtimes(|state| {
        let mut kept = None;
        let mut next = state.spare_parked_tails.take();
        while let Some(mut storage) = next {
            next = storage.next.take();
            if storage.used || storage.is_small_for_reuse() {
                storage.used = false;
                storage.next = kept;
                kept = Some(storage);
            }
        }
        state.spare_parked_tails.set(kept);
    });
}

#[cold]
#[inline(never)]
fn spare_parked_tail() -> Box<ParkedTailStorage> {
    crate::thread_state::try_runtimes(|state| {
        let mut head = state.spare_parked_tails.take()?;
        state.spare_parked_tails.set(head.next.take());
        Some(head)
    })
    .flatten()
    .unwrap_or_default()
}

#[cold]
#[inline(never)]
fn recycle_parked_tail(mut storage: Box<ParkedTailStorage>) {
    storage.used = true;
    storage.groups.clear();
    storage.nodes.clear();
    storage.payload_order.clear();
    crate::thread_state::try_runtimes(|state| {
        let head = state.spare_parked_tails.take();
        if head.as_ref().is_none_or(|first| first.next.is_none()) {
            storage.next = head;
            state.spare_parked_tails.set(Some(storage));
        } else {
            state.spare_parked_tails.set(head);
        }
    });
}

// The writer ends the run when it closes the root's frame.
pub(in crate::slot) struct InsertRun {
    root: AnchorId,
    root_index: usize,
    tail: RunTail,
}

// The records after the new subtree.
enum RunTail {
    // In the table, moved by each insert.
    InPlace { inserts: u32 },
    Parked(ParkedTail),
}

struct ParkedTail {
    storage: Box<ParkedTailStorage>,
    // Where the parked groups, nodes and payloads began in the table.
    group_start: usize,
    node_start: usize,
    payload_start: usize,
    // How far the parked groups' anchors could trail them when they left.
    stale: StaleGroupIndexes,
}

impl SlotTable {
    // Starts an insert run for the group the writer inserted at
    // `root_index`, before other groups, when no run is open. `false` when
    // it started none.
    pub(in crate::slot) fn open_insert_run(&mut self, root_index: usize) -> bool {
        if self.insert_run.is_some() {
            return false;
        }
        self.insert_run = Some(InsertRun {
            root: self.groups[root_index].anchor,
            root_index,
            tail: RunTail::InPlace { inserts: 0 },
        });
        true
    }

    // Notes a record about to enter the table: the records after an open
    // run's subtree leave once its inserts reach `PARK_AFTER_INSERTS`.
    #[inline]
    pub(in crate::slot) fn has_insert_run(&self) -> bool {
        self.insert_run.is_some()
    }

    #[inline]
    pub(in crate::slot) fn note_run_insert(&mut self) {
        if self.insert_run.is_some() {
            self.count_run_insert();
        }
    }

    #[inline(never)]
    fn count_run_insert(&mut self) {
        if let Some(InsertRun {
            tail: RunTail::InPlace { inserts },
            ..
        }) = &mut self.insert_run
        {
            *inserts += 1;
            if *inserts >= PARK_AFTER_INSERTS {
                self.park_run_tail();
            }
        }
    }

    // Ends the open run: the parked records come back after the run's
    // records, which leaves the table whole for any reader.
    #[inline]
    pub(crate) fn settle_insert_run(&mut self) {
        if self.insert_run.is_some() {
            self.end_insert_run();
        }
    }

    #[inline(never)]
    fn end_insert_run(&mut self) {
        if let Some(InsertRun {
            tail: RunTail::Parked(tail),
            ..
        }) = self.insert_run.take()
        {
            self.unpark_run_tail(tail);
        }
    }

    #[cfg(any(test, debug_assertions))]
    pub(in crate::slot) fn insert_run_is_parked(&self) -> bool {
        matches!(
            self.insert_run,
            Some(InsertRun {
                tail: RunTail::Parked(_),
                ..
            })
        )
    }

    #[cold]
    #[inline(never)]
    fn park_run_tail(&mut self) {
        let Some(run) = &self.insert_run else {
            return;
        };
        let tail_start = self
            .groups
            .get(run.root_index)
            .filter(|root| root.anchor == run.root)
            .map(|root| run.root_index + root.subtree_len as usize);
        let Some((tail_start, node_start, payload_start)) = tail_start
            .and_then(|start| Some((start, self.groups.get(start)?)))
            .map(|(start, first)| {
                (
                    start,
                    first.node_start as usize,
                    first.payload_start as usize,
                )
            })
            .filter(|&(_, nodes, payloads)| {
                nodes <= self.nodes.len() && payloads <= self.payloads.len()
            })
        else {
            // Nothing follows the subtree, or its root left its place.
            self.insert_run = None;
            return;
        };
        let mut storage = spare_parked_tail();
        debug_assert!(
            storage.groups.is_empty()
                && storage.nodes.is_empty()
                && storage.payload_order.is_empty(),
            "spare parked tail must be cleared before reuse"
        );
        storage.groups.extend(self.groups.drain(tail_start..));
        storage.nodes.extend(self.nodes.drain(node_start..));
        self.payloads
            .split_off_order_into(payload_start, &mut storage.payload_order);
        let parked = ParkedTail {
            storage,
            group_start: tail_start,
            node_start,
            payload_start,
            stale: self.stale_group_indexes(),
        };
        if let Some(run) = &mut self.insert_run {
            run.tail = RunTail::Parked(parked);
        }
    }

    // Puts the parked records back after the run's records and moves their
    // starts past them. Their anchors trail them by the groups the run
    // added, as after that many inserts; past the bound on that, they are
    // written again.
    #[cold]
    #[inline(never)]
    fn unpark_run_tail(&mut self, mut tail: ParkedTail) {
        let base = self.groups.len();
        let write_indexes =
            !self.note_groups_returned(tail.stale, tail.group_start, base - tail.group_start);
        let node_delta = start_delta(self.nodes.len(), tail.node_start, NodeSegment::NAME);
        let payload_delta = start_delta(
            self.payloads.len(),
            tail.payload_start,
            PayloadSegment::NAME,
        );
        self.groups.append(&mut tail.storage.groups);
        self.nodes.append(&mut tail.storage.nodes);
        self.payloads
            .append_order_from(&mut tail.storage.payload_order);
        recycle_parked_tail(tail.storage);
        shift_group_segment_starts_from::<NodeSegment, _>(&mut self.groups, base, node_delta);
        shift_group_segment_starts_from::<PayloadSegment, _>(&mut self.groups, base, payload_delta);
        if write_indexes {
            // Writes the run's stale indexes and the returned groups' ones.
            self.refresh_group_indexes_from(base);
        }
    }
}

// How far the parked records' starts move: from where they began to the end
// of the run's records.
fn start_delta(run_end: usize, parked_start: usize, field: &'static str) -> i64 {
    checked_usize_to_i64(run_end, field) - checked_usize_to_i64(parked_start, field)
}
