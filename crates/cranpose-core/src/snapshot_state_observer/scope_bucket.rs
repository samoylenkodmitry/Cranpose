use std::rc::Rc;

use smallvec::SmallVec;

use super::{ObservedScope, ScopeEntryRef};

const TOMBSTONE_THRESHOLD: usize = 32;

#[derive(Default)]
pub(super) struct ObservedScopeBucket {
    entries: SmallVec<[(usize, Option<ScopeEntryRef>); 2]>,
    live: usize,
}

impl ObservedScopeBucket {
    pub(super) fn is_empty(&self) -> bool {
        self.live == 0
    }

    pub(super) fn insert(&mut self, entry_id: usize, entry: &ScopeEntryRef) {
        if self.entries.last().is_none_or(|(id, _)| *id < entry_id) {
            if let Some(last) = self.entries.last_mut()
                && last.1.is_none()
            {
                *last = (entry_id, Some(Rc::clone(entry)));
                self.live += 1;
                return;
            }
            self.compact_if_crowded();
            self.entries.push((entry_id, Some(Rc::clone(entry))));
            self.live += 1;
            return;
        }
        let pos = match self.entries.binary_search_by_key(&entry_id, |(id, _)| *id) {
            Ok(pos) => {
                if self.entries[pos].1.is_none() {
                    self.entries[pos].1 = Some(Rc::clone(entry));
                    self.live += 1;
                }
                return;
            }
            Err(pos) => pos,
        };
        if let Some(prev) = pos.checked_sub(1).and_then(|idx| self.entries.get_mut(idx))
            && prev.1.is_none()
        {
            *prev = (entry_id, Some(Rc::clone(entry)));
            self.live += 1;
            return;
        }
        if let Some(slot) = self.entries.get_mut(pos)
            && slot.1.is_none()
        {
            *slot = (entry_id, Some(Rc::clone(entry)));
            self.live += 1;
            return;
        }
        let insert_pos = if self.compact_if_crowded() {
            let Err(recomputed) = self.entries.binary_search_by_key(&entry_id, |(id, _)| *id)
            else {
                return;
            };
            recomputed
        } else {
            pos
        };
        self.entries
            .insert(insert_pos, (entry_id, Some(Rc::clone(entry))));
        self.live += 1;
    }

    pub(super) fn remove(&mut self, entry_id: usize) -> Option<ScopeEntryRef> {
        let pos = self
            .entries
            .binary_search_by_key(&entry_id, |(id, _)| *id)
            .ok()?;
        if self.entries.len() <= TOMBSTONE_THRESHOLD {
            self.live -= 1;
            return self.entries.remove(pos).1;
        }
        let removed = self.entries[pos].1.take()?;
        self.live -= 1;
        if self.live == 0 {
            self.entries.clear();
        } else if self.entries.len() > self.live.saturating_mul(2).max(TOMBSTONE_THRESHOLD) {
            self.compact();
        }
        Some(removed)
    }

    fn compact_if_crowded(&mut self) -> bool {
        if self.entries.len() == self.entries.capacity()
            && self.entries.len() > TOMBSTONE_THRESHOLD
            && (self.entries.len() - self.live) * 4 >= self.entries.len()
        {
            self.compact();
            return true;
        }
        false
    }

    fn compact(&mut self) {
        let mut write = 0;
        for read in 0..self.entries.len() {
            if self.entries[read].1.is_some() {
                if write != read {
                    self.entries.swap(write, read);
                }
                write += 1;
            }
        }
        self.entries.truncate(write);
    }

    pub(super) fn push_entries_into(&self, pending: &mut Vec<ScopeEntryRef>) {
        pending.reserve(self.live);
        for (_, entry) in &self.entries {
            if let Some(entry) = entry {
                pending.push(Rc::clone(entry));
            }
        }
    }

    pub(super) fn clone_into_vec(&self, out: &mut Vec<ObservedScope>) {
        out.reserve(self.live);
        for (id, entry) in &self.entries {
            if let Some(entry) = entry {
                out.push((*id, Rc::clone(entry)));
            }
        }
    }

    pub(super) fn merge_into(
        &self,
        merged: &mut Vec<ObservedScope>,
        scratch: &mut Vec<ObservedScope>,
    ) {
        let incoming = self.entries.as_slice();
        let mut right = 0;
        scratch.clear();
        scratch.reserve(merged.len() + self.live);
        for (left_id, left_entry) in merged.drain(..) {
            while right < incoming.len() {
                let (id, ref entry) = incoming[right];
                let Some(entry) = entry else {
                    right += 1;
                    continue;
                };
                if id > left_id {
                    break;
                }
                if id < left_id {
                    scratch.push((id, Rc::clone(entry)));
                }
                right += 1;
            }
            scratch.push((left_id, left_entry));
        }
        for (id, entry) in &incoming[right..] {
            if let Some(entry) = entry {
                scratch.push((*id, Rc::clone(entry)));
            }
        }
        std::mem::swap(merged, scratch);
    }
}
