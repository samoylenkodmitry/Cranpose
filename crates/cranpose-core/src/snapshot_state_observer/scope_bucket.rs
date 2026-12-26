use std::rc::Rc;

use smallvec::SmallVec;

use super::ScopeEntryRef;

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
            if self.entries.len() == self.entries.capacity()
                && self.entries.len() > TOMBSTONE_THRESHOLD
                && (self.entries.len() - self.live) * 4 >= self.entries.len()
            {
                self.compact();
            }
            self.entries.push((entry_id, Some(Rc::clone(entry))));
            self.live += 1;
            return;
        }
        self.insert_sorted(entry_id, entry);
    }

    #[cold]
    #[inline(never)]
    fn insert_sorted(&mut self, entry_id: usize, entry: &ScopeEntryRef) {
        match self.entries.binary_search_by_key(&entry_id, |(id, _)| *id) {
            Ok(pos) => {
                if let Some(slot) = self.entries.get_mut(pos)
                    && slot.1.is_none()
                {
                    slot.1 = Some(Rc::clone(entry));
                    self.live += 1;
                }
            }
            Err(pos) => {
                self.live += 1;
                let item = (entry_id, Some(Rc::clone(entry)));
                let target = if pos > 0
                    && self
                        .entries
                        .get(pos - 1)
                        .is_some_and(|slot| slot.1.is_none())
                {
                    Some(pos - 1)
                } else if self.entries.get(pos).is_some_and(|slot| slot.1.is_none()) {
                    Some(pos)
                } else {
                    None
                };
                if let Some(slot) = target.and_then(|idx| self.entries.get_mut(idx)) {
                    *slot = item;
                } else {
                    self.entries.insert(pos, item);
                }
            }
        }
    }

    pub(super) fn remove(&mut self, entry_id: usize) -> Option<ScopeEntryRef> {
        let pos = self
            .entries
            .binary_search_by_key(&entry_id, |(id, _)| *id)
            .ok()?;
        let removed = if self.entries.len() <= TOMBSTONE_THRESHOLD {
            self.entries.remove(pos).1?
        } else {
            self.entries.get_mut(pos)?.1.take()?
        };
        self.live -= 1;
        if self.entries.len() > self.live.saturating_mul(2) {
            self.compact();
        }
        Some(removed)
    }

    #[cold]
    #[inline(never)]
    fn compact(&mut self) {
        self.entries.retain(|slot| slot.1.is_some());
    }

    pub(super) fn enqueue_into(&self, pending: &mut Vec<ScopeEntryRef>) {
        if self.live == 0 {
            return;
        }
        pending.reserve(self.live);
        for (_, entry) in &self.entries {
            if let Some(entry) = entry
                && !entry.queued.replace(true)
            {
                pending.push(Rc::clone(entry));
            }
        }
    }
}
