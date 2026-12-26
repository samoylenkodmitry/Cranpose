use std::rc::Rc;

use smallvec::SmallVec;

use super::{ObservedScope, ScopeEntryRef};

const MAX_INLINE_OBSERVED_SCOPES: usize = 32;
const CHUNK_CAP: usize = 32;
const SHRINK_TO_INLINE_OBSERVED_SCOPES: usize = 8;

pub(super) struct ChunkedScopes {
    len: usize,
    chunks: Vec<Vec<ObservedScope>>,
}

pub(super) enum ObservedScopeBucket {
    Small(SmallVec<[ObservedScope; 2]>),
    Large(ChunkedScopes),
}

impl Default for ObservedScopeBucket {
    fn default() -> Self {
        Self::Small(SmallVec::new())
    }
}

pub(super) enum BucketIter<'a> {
    Small(std::slice::Iter<'a, ObservedScope>),
    Large {
        chunks: std::slice::Iter<'a, Vec<ObservedScope>>,
        current: std::slice::Iter<'a, ObservedScope>,
    },
}

impl<'a> Iterator for BucketIter<'a> {
    type Item = (usize, &'a ScopeEntryRef);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Small(iter) => iter.next().map(|(id, entry)| (*id, entry)),
            Self::Large { chunks, current } => loop {
                if let Some((id, entry)) = current.next() {
                    return Some((*id, entry));
                }
                *current = chunks.next()?.iter();
            },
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
            Self::Large(large) => large.len,
        }
    }

    fn iter(&self) -> BucketIter<'_> {
        match self {
            Self::Small(small) => BucketIter::Small(small.iter()),
            Self::Large(large) => BucketIter::Large {
                chunks: large.chunks.iter(),
                current: [].iter(),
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
                *self = Self::spill_to_large(small, pos, entry_id, entry);
            }
            Self::Large(large) => insert_large(large, entry_id, entry),
        }
    }

    #[cold]
    #[inline(never)]
    fn spill_to_large(
        small: &mut SmallVec<[ObservedScope; 2]>,
        pos: usize,
        entry_id: usize,
        entry: &ScopeEntryRef,
    ) -> Self {
        let len = small.len() + 1;
        let mut left = Vec::with_capacity(CHUNK_CAP);
        let mut right = Vec::with_capacity(CHUNK_CAP);
        if pos == small.len() {
            left.extend(small.drain(..));
            right.push((entry_id, Rc::clone(entry)));
        } else {
            let mid = MAX_INLINE_OBSERVED_SCOPES / 2;
            right.extend(small.drain(mid..));
            left.extend(small.drain(..));
            if pos <= mid {
                left.insert(pos, (entry_id, Rc::clone(entry)));
            } else {
                right.insert(pos - mid, (entry_id, Rc::clone(entry)));
            }
        }
        Self::Large(ChunkedScopes {
            len,
            chunks: vec![left, right],
        })
    }

    pub(super) fn remove(&mut self, entry_id: usize) -> Option<ScopeEntryRef> {
        match self {
            Self::Small(small) => {
                let pos = small.binary_search_by_key(&entry_id, |(id, _)| *id).ok()?;
                Some(small.remove(pos).1)
            }
            Self::Large(large) => {
                let removed = remove_large(large, entry_id)?;
                if large.len > 0 && large.len <= SHRINK_TO_INLINE_OBSERVED_SCOPES {
                    *self = shrink_to_small(large);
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
                for chunk in &large.chunks {
                    for (_, entry) in chunk {
                        pending.push(Rc::clone(entry));
                    }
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

#[cold]
#[inline(never)]
fn insert_large(large: &mut ChunkedScopes, entry_id: usize, entry: &ScopeEntryRef) {
    if large
        .chunks
        .last()
        .is_some_and(|chunk| chunk.last().is_some_and(|(id, _)| *id < entry_id))
    {
        if let Some(last) = large.chunks.last_mut()
            && last.len() < CHUNK_CAP
        {
            last.push((entry_id, Rc::clone(entry)));
        } else {
            let mut next = Vec::with_capacity(CHUNK_CAP);
            next.push((entry_id, Rc::clone(entry)));
            large.chunks.push(next);
        }
        large.len += 1;
        return;
    }

    let chunk_idx = large
        .chunks
        .partition_point(|chunk| chunk.last().is_some_and(|(id, _)| *id < entry_id))
        .min(large.chunks.len().saturating_sub(1));
    let chunk = &mut large.chunks[chunk_idx];
    let Err(pos) = chunk.binary_search_by_key(&entry_id, |(id, _)| *id) else {
        return;
    };
    if chunk.len() < CHUNK_CAP {
        chunk.insert(pos, (entry_id, Rc::clone(entry)));
        large.len += 1;
        return;
    }
    let mid = CHUNK_CAP / 2;
    let mut right = Vec::with_capacity(CHUNK_CAP);
    right.extend(chunk.drain(mid..));
    if pos <= mid {
        chunk.insert(pos, (entry_id, Rc::clone(entry)));
    } else {
        right.insert(pos - mid, (entry_id, Rc::clone(entry)));
    }
    large.chunks.insert(chunk_idx + 1, right);
    large.len += 1;
}

#[cold]
#[inline(never)]
fn remove_large(large: &mut ChunkedScopes, entry_id: usize) -> Option<ScopeEntryRef> {
    let chunk_idx = large
        .chunks
        .partition_point(|chunk| chunk.last().is_some_and(|(id, _)| *id < entry_id));
    let chunk = large.chunks.get_mut(chunk_idx)?;
    let pos = chunk.binary_search_by_key(&entry_id, |(id, _)| *id).ok()?;
    let removed = chunk.remove(pos).1;
    large.len -= 1;
    if chunk.is_empty() {
        large.chunks.remove(chunk_idx);
    }
    Some(removed)
}

#[cold]
#[inline(never)]
fn shrink_to_small(large: &mut ChunkedScopes) -> ObservedScopeBucket {
    let mut small = SmallVec::with_capacity(large.len);
    for chunk in large.chunks.drain(..) {
        small.extend(chunk);
    }
    ObservedScopeBucket::Small(small)
}
