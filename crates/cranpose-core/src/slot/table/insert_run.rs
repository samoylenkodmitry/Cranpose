// Groups after an insertion point wait aside in a parked tail so every later
// insert lands at the end of the table's groups without shifting them. As the
// composition pass moves forward, matching existing groups stream one by one
// from the front of the parked tail back into the table, skipped subtrees
// stream in one slice, and unvisited trailing children detach directly from
// the parked tail. Whatever remains returns in one pass when the pass ends or
// when a random-access operation settles the run.

use super::{
    super::{DetachedGroup, DetachedSubtree, GroupKey, GroupRecord},
    SlotTable,
    spare_tails::ParkedTailStorage,
};
use crate::AnchorId;

// Small tails stay in place until `PARK_AFTER_INSERTS` groups have entered;
// larger tails park sooner once `inserts * tail_len >= PARK_SHIFT_WORK`. Each
// insert moves the tail once, and a park moves it out and back, so a tail
// never parks before `MIN_PARK_INSERTS`.
const PARK_AFTER_INSERTS: u32 = 8;
const MIN_PARK_INSERTS: u32 = 2;
const PARK_SHIFT_WORK: usize = 2048;
const PARKED_SIBLING_CACHE_THRESHOLD: usize = 16;

#[cold]
#[inline(never)]
fn spare_parked_tail(tail_len: usize) -> Box<ParkedTailStorage> {
    crate::thread_state::try_runtimes(|state| state.spare_tails.take(tail_len))
        .flatten()
        .unwrap_or_default()
}

#[cold]
#[inline(never)]
fn recycle_parked_tail(storage: Box<ParkedTailStorage>) {
    crate::thread_state::try_runtimes(|state| state.spare_tails.give_back(storage));
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::slot) enum ParkedChildLookup {
    FrontMatch,
    LaterSibling,
    Absent,
}

// A pass-scoped insert run waiting on the first group after the cursor.
// Kept at 16 bytes inline on `SlotTable` by housing parked cursors inside the
// recycled `Box<ParkedTailStorage>`.
pub(in crate::slot) enum InsertRun {
    None,
    // In the table, moved by each insert or detach.
    InPlace { tail_anchor: AnchorId, inserts: u32 },
    Parked(Box<ParkedTailStorage>),
}

const _: () = assert!(
    size_of::<InsertRun>() <= 16,
    "InsertRun stays at most 16 B inline on SlotTable"
);

impl ParkedTailStorage {
    #[inline]
    fn remaining_groups(&self) -> &[GroupRecord] {
        &self.groups[self.group_cursor..]
    }

    #[inline]
    fn remaining_group_count(&self) -> usize {
        self.groups.len().saturating_sub(self.group_cursor)
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.group_cursor >= self.groups.len()
    }

    fn clear_for_recycle(&mut self) {
        self.groups.clear();
        self.sibling_keys.clear();
        self.sibling_keys_parent = None;
    }
}

impl SlotTable {
    // Starts an insert run waiting on `tail_anchor`, or re-pins an in-place
    // run after intervening reused groups and counts the new insert.
    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn open_or_continue_insert_run(&mut self, tail_anchor: AnchorId) {
        match &mut self.insert_run {
            InsertRun::None => {
                self.insert_run = InsertRun::InPlace {
                    tail_anchor,
                    inserts: 0,
                };
            }
            InsertRun::InPlace {
                tail_anchor: existing,
                ..
            } if !existing.is_valid() => {
                *existing = tail_anchor;
                self.count_run_insert();
            }
            InsertRun::InPlace { .. } | InsertRun::Parked(_) => {}
        }
    }

    // Clears the pinned tail anchor of an in-place run when the pass advances
    // into an existing group, keeping the pass's shift count so later inserts
    // or detaches can still park the tail while subsequent kept groups return
    // to the fast `begin_expected_group` path.
    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn advance_in_place_run(&mut self) {
        if let InsertRun::InPlace { tail_anchor, .. } = &mut self.insert_run {
            *tail_anchor = AnchorId::INVALID;
        }
    }

    // Records an in-place detach before `tail_index` so repeated detaches
    // before a large tail park the tail just like repeated inserts.
    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn note_detach_before_tail(&mut self, tail_index: usize) {
        let Some(tail_anchor) = self.groups.get(tail_index).map(|group| group.anchor) else {
            return;
        };
        match &mut self.insert_run {
            InsertRun::None => {
                self.insert_run = InsertRun::InPlace {
                    tail_anchor,
                    inserts: 1,
                };
            }
            InsertRun::InPlace {
                tail_anchor: existing,
                ..
            } => {
                *existing = tail_anchor;
                self.count_run_insert();
            }
            InsertRun::Parked(_) => {}
        }
    }

    #[inline]
    pub(in crate::slot) fn has_insert_run(&self) -> bool {
        !matches!(self.insert_run, InsertRun::None)
    }

    #[inline]
    pub(in crate::slot) fn insert_run_needs_slow_begin(&self) -> bool {
        match &self.insert_run {
            InsertRun::Parked(_) => true,
            InsertRun::InPlace { tail_anchor, .. } => tail_anchor.is_valid(),
            InsertRun::None => false,
        }
    }

    #[inline]
    pub(in crate::slot) fn insert_run_is_parked(&self) -> bool {
        matches!(self.insert_run, InsertRun::Parked(_))
    }

    #[inline]
    pub(in crate::slot) fn parked_group_count(&self) -> usize {
        match &self.insert_run {
            InsertRun::Parked(tail) => tail.remaining_group_count(),
            InsertRun::None | InsertRun::InPlace { .. } => 0,
        }
    }

    #[inline]
    pub(in crate::slot) fn front_parked_group(&self) -> Option<&GroupRecord> {
        match &self.insert_run {
            InsertRun::Parked(tail) => tail.remaining_groups().first(),
            InsertRun::None | InsertRun::InPlace { .. } => None,
        }
    }

    fn parked_tail(&self) -> Option<&ParkedTailStorage> {
        match &self.insert_run {
            InsertRun::Parked(tail) => Some(tail),
            InsertRun::None | InsertRun::InPlace { .. } => None,
        }
    }

    // Logical-view helpers for cold introspection when a tail is parked.
    pub(in crate::slot) fn parked_groups(&self) -> &[GroupRecord] {
        self.parked_tail()
            .map_or(&[], ParkedTailStorage::remaining_groups)
    }

    pub(in crate::slot) fn parked_anchor_logical_index(&self, anchor: AnchorId) -> Option<usize> {
        self.parked_groups()
            .iter()
            .position(|group| group.anchor == anchor)
            .map(|offset| self.groups.len() + offset)
    }

    // Notes a record about to enter the table: once the run crosses the park
    // threshold, the records from `tail_anchor` onward wait aside.
    #[inline]
    pub(in crate::slot) fn note_run_insert(&mut self) {
        if matches!(self.insert_run, InsertRun::InPlace { .. }) {
            self.count_run_insert();
        }
    }

    #[cold]
    #[inline(never)]
    fn count_run_insert(&mut self) {
        let InsertRun::InPlace {
            tail_anchor,
            inserts,
        } = &mut self.insert_run
        else {
            return;
        };
        let anchor = *tail_anchor;
        if !anchor.is_valid() {
            return;
        }
        *inserts += 1;
        let count = *inserts;
        if count < MIN_PARK_INSERTS {
            return;
        }
        if count >= PARK_AFTER_INSERTS {
            self.park_run_tail(anchor);
            return;
        }
        if let Some(tail_start) = self.active_group_index(anchor) {
            let tail_len = self.groups.len().saturating_sub(tail_start);
            if (count as usize).saturating_mul(tail_len) >= PARK_SHIFT_WORK {
                self.park_run_tail(anchor);
            }
        }
    }

    // Ends the open run: any remaining parked records come back after the
    // cursor, leaving the table whole for any reader.
    #[inline]
    pub(crate) fn settle_insert_run(&mut self) {
        if self.has_insert_run() {
            self.end_insert_run();
        }
    }

    #[cold]
    #[inline(never)]
    fn end_insert_run(&mut self) {
        if let InsertRun::Parked(tail) = std::mem::replace(&mut self.insert_run, InsertRun::None) {
            self.unpark_run_tail(tail);
        }
    }

    fn finish_empty_parked_run(&mut self) {
        if let InsertRun::Parked(mut tail) =
            std::mem::replace(&mut self.insert_run, InsertRun::None)
        {
            debug_assert!(
                tail.is_empty(),
                "empty parked tail must have no remaining groups"
            );
            self.restore_stale_group_indexes(tail.stale);
            tail.clear_for_recycle();
            recycle_parked_tail(tail);
        }
    }

    // Checks whether `key` matches the front parked child of `parent`, a later
    // parked direct child of `parent`, or neither.
    #[inline(never)]
    pub(in crate::slot) fn parked_child_lookup(
        &mut self,
        parent: AnchorId,
        key: GroupKey,
    ) -> ParkedChildLookup {
        let InsertRun::Parked(tail) = &mut self.insert_run else {
            return ParkedChildLookup::Absent;
        };
        let slice = tail.remaining_groups();
        let Some(first) = slice.first() else {
            return ParkedChildLookup::Absent;
        };
        if first.parent_anchor != parent {
            return ParkedChildLookup::Absent;
        }
        if first.matches_key(&key, &self.explicit_keys) {
            return ParkedChildLookup::FrontMatch;
        }
        if tail.sibling_keys_parent == Some(parent) {
            return if tail.sibling_keys.contains(&key) {
                ParkedChildLookup::LaterSibling
            } else {
                ParkedChildLookup::Absent
            };
        }
        let first_subtree_len = first.subtree_len as usize;
        let mut index = first_subtree_len;
        let mut scanned = 0usize;
        while let Some(group) = slice.get(index) {
            if group.parent_anchor != parent {
                break;
            }
            if group.matches_key(&key, &self.explicit_keys) {
                return ParkedChildLookup::LaterSibling;
            }
            scanned += 1;
            let step = group.subtree_len as usize;
            if step == 0 {
                break;
            }
            index = index.saturating_add(step);
        }
        if scanned > PARKED_SIBLING_CACHE_THRESHOLD {
            tail.sibling_keys.clear();
            let mut fill_index = first_subtree_len;
            let base = tail.group_cursor;
            while let Some(group) = tail.groups.get(base + fill_index) {
                if group.parent_anchor != parent {
                    break;
                }
                tail.sibling_keys
                    .insert(self.explicit_keys.group_key(group));
                let step = group.subtree_len as usize;
                if step == 0 {
                    break;
                }
                fill_index = fill_index.saturating_add(step);
            }
            tail.sibling_keys_parent = Some(parent);
        }
        ParkedChildLookup::Absent
    }

    // Moves the front group of the parked tail onto the end of the active
    // table.
    #[inline(never)]
    pub(in crate::slot) fn stream_front_group(&mut self) -> Option<AnchorId> {
        let InsertRun::Parked(tail) = &mut self.insert_run else {
            return None;
        };
        if tail.is_empty() {
            return None;
        }
        let group = tail.groups[tail.group_cursor].take_for_stream();
        tail.group_cursor += 1;
        let new_group_index = self.groups.len();
        let anchor = group.anchor;
        self.groups.push(group);
        self.anchors.move_active(anchor, new_group_index);
        if tail.is_empty() {
            self.finish_empty_parked_run();
        }
        Some(anchor)
    }

    // Moves the remaining parked descendants of the open group at `group_index`
    // onto the end of the active table so `skip_group` / `skip_and_end_group`
    // can inspect and advance past the whole subtree without unparking the rest
    // of the table.
    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn stream_parked_subtree_for(&mut self, group_index: usize) {
        let Some(group) = self.groups.get(group_index) else {
            return;
        };
        let end = group_index.saturating_add(group.subtree_len as usize);
        if end <= self.groups.len() {
            return;
        }
        let rem = end - self.groups.len();
        let InsertRun::Parked(tail) = &mut self.insert_run else {
            return;
        };
        if rem > tail.remaining_group_count() {
            self.settle_insert_run();
            return;
        }
        let base = self.groups.len();
        let end_cursor = tail.group_cursor + rem;
        if end_cursor == tail.groups.len() {
            self.groups.extend(tail.groups.drain(tail.group_cursor..));
            tail.group_cursor = tail.groups.len();
        } else {
            self.groups.reserve(rem);
            for slot in &mut tail.groups[tail.group_cursor..end_cursor] {
                self.groups.push(slot.take_for_stream());
            }
            tail.group_cursor = end_cursor;
        }
        if tail.is_empty() {
            self.finish_empty_parked_run();
        }
        for (index, g) in (base..self.groups.len()).zip(&self.groups[base..]) {
            self.anchors.move_active(g.anchor, index);
        }
    }

    // Detaches direct children of `parent` sitting at the front of the parked
    // tail directly into `DetachedSubtree`s without shifting later groups.
    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn detach_parked_children(
        &mut self,
        parent: AnchorId,
    ) -> Vec<DetachedSubtree> {
        let mut detached = Vec::new();
        while let Some(front) = self.front_parked_group() {
            if front.parent_anchor != parent {
                break;
            }
            let (span, root_node_count) = (front.subtree_len as usize, front.subtree_node_count);
            if span == 0 || span > self.parked_group_count() {
                self.settle_insert_run();
                break;
            }
            let InsertRun::Parked(tail) = &mut self.insert_run else {
                break;
            };
            let explicit_keys = &mut self.explicit_keys;
            let end_cursor = tail.group_cursor + span;
            let groups = tail.groups[tail.group_cursor..end_cursor]
                .iter_mut()
                .map(|slot| {
                    let record = slot.take_for_stream();
                    let explicit = if record.has_explicit_key() {
                        explicit_keys.remove(record.anchor)
                    } else {
                        None
                    };
                    DetachedGroup::new(record, explicit)
                })
                .collect();
            tail.group_cursor = end_cursor;
            let became_empty = tail.is_empty();
            detached.push(self.finish_detached_subtree(parent, groups, root_node_count, None));
            if became_empty {
                self.finish_empty_parked_run();
                break;
            }
        }
        detached
    }

    #[cold]
    #[inline(never)]
    fn park_run_tail(&mut self, tail_anchor: AnchorId) {
        let tail_start = self.active_group_index(tail_anchor);
        let Some(tail_start) = tail_start.filter(|&start| start < self.groups.len()) else {
            // Nothing follows the cursor, or the anchor left its place.
            self.insert_run = InsertRun::None;
            return;
        };
        let mut storage = spare_parked_tail(self.groups.len() - tail_start);
        debug_assert!(
            storage.groups.is_empty() && storage.sibling_keys.is_empty(),
            "spare parked tail must be cleared before reuse"
        );
        storage.groups.extend(self.groups.drain(tail_start..));
        storage.group_cursor = 0;
        storage.group_start = tail_start;
        storage.stale = self.arm_parked_index_guard();
        storage.sibling_keys_parent = None;
        self.insert_run = InsertRun::Parked(storage);
    }

    // Puts the remaining parked groups back after the cursor.
    #[cold]
    #[inline(never)]
    fn unpark_run_tail(&mut self, mut tail: Box<ParkedTailStorage>) {
        let saved_stale = tail.stale;
        self.restore_stale_group_indexes(saved_stale);
        if tail.is_empty() {
            tail.clear_for_recycle();
            recycle_parked_tail(tail);
            return;
        }
        let base = self.groups.len();
        let orig_start = tail.group_start + tail.group_cursor;
        let write_indexes = base < orig_start
            || !self.note_groups_returned(saved_stale, orig_start, base - orig_start);
        self.groups.extend(tail.groups.drain(tail.group_cursor..));
        tail.clear_for_recycle();
        recycle_parked_tail(tail);
        if write_indexes {
            // Writes any earlier stale indexes and the returned groups' ones.
            self.refresh_group_indexes_from(base);
        }
    }
}
