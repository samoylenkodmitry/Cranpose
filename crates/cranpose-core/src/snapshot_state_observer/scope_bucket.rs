use std::rc::Rc;

use smallvec::SmallVec;

use super::{ObservedScope, ScopeEntryRef};
use crate::collections::map::{Entry, HashMap};

const MAX_INLINE_OBSERVED_SCOPES: usize = 32;
const SHRINK_TO_INLINE_OBSERVED_SCOPES: usize = 8;

pub(super) struct LargeScopeBucket {
    entries: HashMap<usize, ScopeEntryRef>,
    sorted_ids: Vec<usize>,
    dirty: bool,
}

impl LargeScopeBucket {
    #[cold]
    #[inline(never)]
    fn ensure_sorted(&mut self) {
        if !self.dirty {
            return;
        }
        self.sorted_ids.clear();
        self.sorted_ids.extend(self.entries.keys().copied());
        self.sorted_ids.sort_unstable();
        self.dirty = false;
    }
}

pub(super) enum ObservedScopeBucket {
    Small(SmallVec<[ObservedScope; 2]>),
    Large(Box<LargeScopeBucket>),
}

impl Default for ObservedScopeBucket {
    fn default() -> Self {
        Self::Small(SmallVec::new())
    }
}

pub(super) enum BucketIter<'a> {
    Small(std::slice::Iter<'a, ObservedScope>),
    Large {
        ids: std::slice::Iter<'a, usize>,
        entries: &'a HashMap<usize, ScopeEntryRef>,
    },
}

impl<'a> Iterator for BucketIter<'a> {
    type Item = (usize, &'a ScopeEntryRef);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Small(iter) => iter.next().map(|(id, entry)| (*id, entry)),
            Self::Large { ids, entries } => {
                for &id in ids.by_ref() {
                    if let Some(entry) = entries.get(&id) {
                        return Some((id, entry));
                    }
                }
                None
            }
        }
    }
}

impl ObservedScopeBucket {
    pub(super) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub(super) fn len(&self) -> usize {
        match self {
            Self::Small(small) => small.len(),
            Self::Large(large) => large.entries.len(),
        }
    }

    pub(super) fn prepare_for_read(&mut self) {
        if let Self::Large(large) = self {
            large.ensure_sorted();
        }
    }

    fn iter(&self) -> BucketIter<'_> {
        match self {
            Self::Small(small) => BucketIter::Small(small.iter()),
            Self::Large(large) => BucketIter::Large {
                ids: large.sorted_ids.iter(),
                entries: &large.entries,
            },
        }
    }

    pub(super) fn insert(&mut self, entry_id: usize, entry: &ScopeEntryRef) {
        match self {
            Self::Small(small) => {
                let pos = if small.last().is_none_or(|(id, _)| *id < entry_id) {
                    small.len()
                } else {
                    let Err(pos) = small.binary_search_by_key(&entry_id, |(id, _)| *id) else {
                        return;
                    };
                    pos
                };
                if small.len() < MAX_INLINE_OBSERVED_SCOPES {
                    small.insert(pos, (entry_id, Rc::clone(entry)));
                    return;
                }
                *self = Self::spill_to_large(small, entry_id, entry);
            }
            Self::Large(large) => insert_large(large, entry_id, entry),
        }
    }

    #[cold]
    #[inline(never)]
    fn spill_to_large(
        small: &mut SmallVec<[ObservedScope; 2]>,
        entry_id: usize,
        entry: &ScopeEntryRef,
    ) -> Self {
        let mut entries = HashMap::default();
        entries.reserve(small.len() + 1);
        let mut sorted_ids = Vec::with_capacity(small.len() + 1);
        for (id, existing) in small.drain(..) {
            sorted_ids.push(id);
            entries.insert(id, existing);
        }
        let dirty = sorted_ids.last().is_some_and(|&last| last >= entry_id);
        if !dirty {
            sorted_ids.push(entry_id);
        }
        entries.insert(entry_id, Rc::clone(entry));
        Self::Large(Box::new(LargeScopeBucket {
            entries,
            sorted_ids,
            dirty,
        }))
    }

    pub(super) fn remove(&mut self, entry_id: usize) -> Option<ScopeEntryRef> {
        match self {
            Self::Small(small) => {
                let pos = small.binary_search_by_key(&entry_id, |(id, _)| *id).ok()?;
                Some(small.remove(pos).1)
            }
            Self::Large(large) => {
                let removed = large.entries.remove(&entry_id)?;
                large.dirty = true;
                if !large.entries.is_empty()
                    && large.entries.len() <= SHRINK_TO_INLINE_OBSERVED_SCOPES
                {
                    *self = shrink_to_small(large);
                }
                Some(removed)
            }
        }
    }

    pub(super) fn push_entries_into(&mut self, pending: &mut Vec<ScopeEntryRef>) {
        self.prepare_for_read();
        pending.reserve(self.len());
        for (_, entry) in self.iter() {
            pending.push(Rc::clone(entry));
        }
    }

    pub(super) fn clone_into_vec(&self, out: &mut Vec<ObservedScope>) {
        out.reserve(self.len());
        for (id, entry) in self.iter() {
            out.push((id, Rc::clone(entry)));
        }
    }

    pub(super) fn merge_into(
        &self,
        merged: &mut Vec<ObservedScope>,
        scratch: &mut Vec<ObservedScope>,
    ) {
        scratch.clear();
        scratch.reserve(merged.len() + self.len());
        let mut right = self.iter().peekable();
        for (left_id, left_entry) in merged.drain(..) {
            while let Some(&(right_id, right_entry)) = right.peek() {
                if right_id >= left_id {
                    break;
                }
                scratch.push((right_id, Rc::clone(right_entry)));
                right.next();
            }
            if right
                .peek()
                .is_some_and(|&(right_id, _)| right_id == left_id)
            {
                right.next();
            }
            scratch.push((left_id, left_entry));
        }
        for (right_id, right_entry) in right {
            scratch.push((right_id, Rc::clone(right_entry)));
        }
        std::mem::swap(merged, scratch);
    }
}

#[cold]
#[inline(never)]
fn insert_large(large: &mut LargeScopeBucket, entry_id: usize, entry: &ScopeEntryRef) {
    let Entry::Vacant(slot) = large.entries.entry(entry_id) else {
        return;
    };
    slot.insert(Rc::clone(entry));
    if !large.dirty {
        if large.sorted_ids.last().is_none_or(|&last| last < entry_id) {
            large.sorted_ids.push(entry_id);
        } else {
            large.dirty = true;
        }
    }
}

#[cold]
#[inline(never)]
fn shrink_to_small(large: &mut LargeScopeBucket) -> ObservedScopeBucket {
    large.ensure_sorted();
    let mut small = SmallVec::with_capacity(large.sorted_ids.len());
    for &id in &large.sorted_ids {
        if let Some(entry) = large.entries.remove(&id) {
            small.push((id, entry));
        }
    }
    ObservedScopeBucket::Small(small)
}
