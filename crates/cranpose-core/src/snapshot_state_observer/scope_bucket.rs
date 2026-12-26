use std::{collections::BTreeMap, rc::Rc};

use smallvec::SmallVec;

use super::{ObservedScope, ScopeEntryRef};

const MAX_INLINE_OBSERVED_SCOPES: usize = 32;
const SHRINK_TO_INLINE_OBSERVED_SCOPES: usize = 8;

pub(super) enum ObservedScopeBucket {
    Small(SmallVec<[ObservedScope; 2]>),
    Large(BTreeMap<usize, ScopeEntryRef>),
}

impl Default for ObservedScopeBucket {
    fn default() -> Self {
        Self::Small(SmallVec::new())
    }
}

pub(super) enum BucketIter<'a> {
    Small(std::slice::Iter<'a, ObservedScope>),
    Large(std::collections::btree_map::Iter<'a, usize, ScopeEntryRef>),
}

impl<'a> Iterator for BucketIter<'a> {
    type Item = (usize, &'a ScopeEntryRef);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Small(iter) => iter.next().map(|(id, entry)| (*id, entry)),
            Self::Large(iter) => iter.next().map(|(id, entry)| (*id, entry)),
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
            Self::Large(large) => large.len(),
        }
    }

    pub(super) fn iter(&self) -> BucketIter<'_> {
        match self {
            Self::Small(small) => BucketIter::Small(small.iter()),
            Self::Large(large) => BucketIter::Large(large.iter()),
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
                let mut large = BTreeMap::new();
                for (id, existing) in small.drain(..) {
                    large.insert(id, existing);
                }
                large.insert(entry_id, Rc::clone(entry));
                *self = Self::Large(large);
            }
            Self::Large(large) => {
                large.entry(entry_id).or_insert_with(|| Rc::clone(entry));
            }
        }
    }

    pub(super) fn remove(&mut self, entry_id: usize) -> Option<ScopeEntryRef> {
        match self {
            Self::Small(small) => {
                let pos = small.binary_search_by_key(&entry_id, |(id, _)| *id).ok()?;
                Some(small.remove(pos).1)
            }
            Self::Large(large) => {
                let removed = large.remove(&entry_id)?;
                if !large.is_empty() && large.len() <= SHRINK_TO_INLINE_OBSERVED_SCOPES {
                    let mut small = SmallVec::with_capacity(large.len());
                    small.extend(std::mem::take(large));
                    *self = Self::Small(small);
                }
                Some(removed)
            }
        }
    }

    pub(super) fn push_entries_into(&self, pending: &mut Vec<ScopeEntryRef>) {
        pending.reserve(self.len());
        match self {
            Self::Small(small) => {
                for (_, entry) in small {
                    pending.push(Rc::clone(entry));
                }
            }
            Self::Large(large) => {
                for entry in large.values() {
                    pending.push(Rc::clone(entry));
                }
            }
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
