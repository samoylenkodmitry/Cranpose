// Whether an update put the children a record keeps in another order. A
// builder may empty a record's items and fill them again within an update,
// so the first change of a record's items in an update notes its children.
// Settling reports the smallest set outside an increasing order so untouched
// siblings stay out of frame damage.

use cranpose_core::{RecordId, RecordRef};

use super::{Item, RecordEvent, SceneStore};

#[derive(Clone, Default)]
pub(crate) struct ChildOrder {
    // By row, one past the round of notes that noted the record's children:
    // a round lasts an update.
    noted: Vec<u64>,
    round: u64,
    // Noted record with its span in `before` plus whether a non-child item
    // sat between two children when noted.
    records: Vec<NotedRecord>,
    before: Vec<RecordRef>,
    stamps: Stamps,
}

#[derive(Clone, Copy)]
struct NotedRecord {
    record: RecordRef,
    start: usize,
    end: usize,
    interleaved: bool,
}

// Transient scratch reused across updates; cloning starts empty.
#[derive(Default)]
struct Stamps {
    rows: Vec<(u64, usize)>,
    stamp: u64,
    kept: Vec<RecordId>,
    // Packed scratch holding kept positions; ranks; tails.
    work: Vec<usize>,
}

impl Clone for Stamps {
    fn clone(&self) -> Self {
        Self::default()
    }
}

enum OrderChange {
    Same,
    Whole,
    Children(usize),
}

fn has_interleaved_non_child(items: &[Item]) -> bool {
    let mut seen_child = false;
    let mut seen_gap = false;
    for item in items {
        if item.as_child().is_some() {
            if seen_gap {
                return true;
            }
            seen_child = true;
        } else if seen_child {
            seen_gap = true;
        }
    }
    false
}

fn matches_child(entry: RecordRef, child: RecordId, generations: &[u32]) -> bool {
    entry.id == child && generations.get(child.index()).copied() == Some(entry.generation)
}

impl ChildOrder {
    // Notes the children among `items`, the items of `record` before the
    // first change of them in the update in progress.
    pub(super) fn note(&mut self, record: RecordRef, items: &[Item], generations: &[u32]) {
        let row = record.id.index();
        if row >= self.noted.len() {
            self.noted.resize(row + 1, 0);
        }
        let mark = self.round + 1;
        if self.noted[row] == mark {
            return;
        }
        self.noted[row] = mark;
        let start = self.before.len();
        for item in items {
            if let Some(id) = item.as_child()
                && let Some(&generation) = generations.get(id.index())
            {
                self.before.push(RecordRef { id, generation });
            }
        }
        // A record that kept no children cannot put them in another order.
        if self.before.len() > start {
            self.records.push(NotedRecord {
                record,
                start,
                end: self.before.len(),
                interleaved: has_interleaved_non_child(items),
            });
        }
    }
}

// Logs the reordered children (or the record itself when non-child items sit
// between children) for each noted record whose kept children changed order.
pub(super) fn settle(store: &mut SceneStore) {
    // Most updates note no record's children: each round still ends.
    if store.order.records.is_empty() {
        store.order.round += 1;
        return;
    }
    let mut order = std::mem::take(&mut store.order);
    for &entry in &order.records {
        let Some(id) = store.resolve(entry.record) else {
            continue;
        };
        let items = store.items(id);
        let old = order.before.get(entry.start..entry.end).unwrap_or_default();
        match order
            .stamps
            .collect_displaced(old, items, &store.generations, entry.interleaved)
        {
            OrderChange::Same => {}
            OrderChange::Whole => store.log(RecordEvent::Changed, id),
            OrderChange::Children(from) => {
                for &child in order.stamps.kept.get(from..).unwrap_or_default() {
                    store.log(RecordEvent::Changed, child);
                }
            }
        }
    }
    order.records.clear();
    order.before.clear();
    order.round += 1;
    store.order = order;
}

impl Stamps {
    #[inline(never)]
    fn collect_displaced(
        &mut self,
        old: &[RecordRef],
        new: &[Item],
        generations: &[u32],
        had_interleaved: bool,
    ) -> OrderChange {
        let mut old_start = 0;
        let mut new_start = 0;
        while let Some(item) = new.get(new_start) {
            let Some(new_id) = item.as_child() else {
                new_start += 1;
                continue;
            };
            let Some(&entry) = old.get(old_start) else {
                break;
            };
            if !matches_child(entry, new_id, generations) {
                break;
            }
            old_start += 1;
            new_start += 1;
        }
        if old_start == old.len() && new_start == new.len() {
            return OrderChange::Same;
        }
        let mut old_end = old.len();
        let mut new_end = new.len();
        while new_end > new_start && old_end > old_start {
            let Some(new_id) = new.get(new_end - 1).copied().and_then(Item::as_child) else {
                new_end -= 1;
                continue;
            };
            if !matches_child(old[old_end - 1], new_id, generations) {
                break;
            }
            old_end -= 1;
            new_end -= 1;
        }
        if old_end - old_start < 2 {
            return OrderChange::Same;
        }
        self.stamp += 1;
        let stamp = self.stamp;
        let mut ordinal = 0usize;
        for item in &new[new_start..new_end] {
            if let Some(child) = item.as_child() {
                let row = child.index();
                if row >= self.rows.len() {
                    self.rows.resize(row + 1, (0, 0));
                }
                self.rows[row] = (stamp, ordinal);
                ordinal += 1;
            }
        }
        self.kept.clear();
        self.work.clear();
        let mut last = None;
        let mut reordered = false;
        for &entry in &old[old_start..old_end] {
            let row = entry.id.index();
            let Some(&(seen, position)) = self.rows.get(row) else {
                continue;
            };
            if seen != stamp || !matches_child(entry, entry.id, generations) {
                continue;
            }
            reordered |= last.is_some_and(|prev| position < prev);
            last = Some(position);
            self.kept.push(entry.id);
            self.work.push(position);
        }
        if !reordered {
            return OrderChange::Same;
        }
        if had_interleaved || has_interleaved_non_child(new) {
            return OrderChange::Whole;
        }
        OrderChange::Children(self.compact_outside_lis())
    }

    // Compacts `self.kept` in place to hold only entries outside a longest
    // increasing subsequence of the positions stored in `self.work[..count]`.
    fn compact_outside_lis(&mut self) -> usize {
        let count = self.kept.len();
        self.work.resize(count * 2, 0);
        let tails_base = count * 2;
        let mut tails = 0usize;
        for index in 0..count {
            let position = self.work[index];
            let mut low = 0usize;
            let mut high = tails;
            while low < high {
                let mid = low + (high - low) / 2;
                if self.work[tails_base + mid] < position {
                    low = mid + 1;
                } else {
                    high = mid;
                }
            }
            if low < tails {
                self.work[tails_base + low] = position;
            } else {
                self.work.push(position);
                tails += 1;
            }
            self.work[count + index] = low + 1;
        }
        let mut need = tails;
        let mut upper = None;
        let mut write = count;
        for index in (0..count).rev() {
            let position = self.work[index];
            if need > 0
                && self.work[count + index] == need
                && upper.is_none_or(|limit| position < limit)
            {
                upper = Some(position);
                need -= 1;
            } else {
                write -= 1;
                self.kept[write] = self.kept[index];
            }
        }
        write
    }
}
