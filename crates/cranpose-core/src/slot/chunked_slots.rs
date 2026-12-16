// Dense indexable slot storage backed by progressive fixed-size chunks,
// avoiding large contiguous reallocations as payload counts grow while
// keeping O(1) bit-shift indexing and compact initial footprints.

use std::ops::{Index, IndexMut};

use crate::collections::growth_slack::GrowthSlack;

#[cfg(target_pointer_width = "32")]
const CHUNK_SHIFT: u32 = 8;
#[cfg(not(target_pointer_width = "32"))]
const CHUNK_SHIFT: u32 = 10;

const CHUNK_LEN: usize = 1 << CHUNK_SHIFT;
const CHUNK_MASK: usize = CHUNK_LEN - 1;
const FIRST_CHUNK_CAP: usize = 4;

#[derive(Clone)]
pub(in crate::slot) struct ChunkedSlots<T> {
    chunks: Vec<Vec<Option<T>>>,
    len: usize,
}

impl<T> Default for ChunkedSlots<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ChunkedSlots<T> {
    pub(in crate::slot) fn new() -> Self {
        Self {
            chunks: Vec::new(),
            len: 0,
        }
    }

    pub(in crate::slot) fn with_exact_capacity(count: usize) -> Self {
        if count == 0 {
            return Self::new();
        }
        let full_chunks = count >> CHUNK_SHIFT;
        let rem = count & CHUNK_MASK;
        let chunk_count = full_chunks + usize::from(rem > 0);
        let mut chunks = Vec::with_capacity(chunk_count);
        for _ in 0..full_chunks {
            chunks.push(Vec::with_capacity(CHUNK_LEN));
        }
        if rem > 0 {
            chunks.push(Vec::with_capacity(rem));
        }
        Self { chunks, len: 0 }
    }

    #[cfg(any(test, debug_assertions))]
    #[inline]
    pub(in crate::slot) fn len(&self) -> usize {
        self.len
    }

    #[cfg(test)]
    #[inline]
    pub(in crate::slot) fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(in crate::slot) fn capacity(&self) -> usize {
        self.chunks.iter().map(Vec::capacity).sum()
    }

    pub(in crate::slot) fn heap_bytes(&self) -> usize {
        self.chunks.capacity() * size_of::<Vec<Option<T>>>()
            + self.capacity() * size_of::<Option<T>>()
    }

    #[inline]
    pub(in crate::slot) fn push(&mut self, value: Option<T>) -> usize {
        let index = self.len;
        let chunk_idx = index >> CHUNK_SHIFT;
        if chunk_idx == self.chunks.len() {
            let cap = if chunk_idx == 0 {
                FIRST_CHUNK_CAP
            } else {
                CHUNK_LEN
            };
            self.chunks.push(Vec::with_capacity(cap));
        }
        let chunk = &mut self.chunks[chunk_idx];
        if chunk.len() == chunk.capacity() {
            grow_chunk(chunk);
        }
        chunk.push(value);
        self.len = index + 1;
        index
    }

    #[inline]
    pub(in crate::slot) fn slot(&self, index: usize) -> Option<&Option<T>> {
        self.chunks
            .get(index >> CHUNK_SHIFT)?
            .get(index & CHUNK_MASK)
    }

    #[inline]
    pub(in crate::slot) fn slot_mut(&mut self, index: usize) -> Option<&mut Option<T>> {
        self.chunks
            .get_mut(index >> CHUNK_SHIFT)?
            .get_mut(index & CHUNK_MASK)
    }

    pub(in crate::slot) fn iter_mut(&mut self) -> impl Iterator<Item = &mut Option<T>> {
        self.chunks.iter_mut().flat_map(|chunk| chunk.iter_mut())
    }

    pub(in crate::slot) fn clear(&mut self) {
        self.chunks.clear();
        self.len = 0;
    }

    pub(in crate::slot) fn shrink_to_fit(&mut self) {
        let used_chunks = self.len.div_ceil(CHUNK_LEN);
        self.chunks.truncate(used_chunks);
        for chunk in &mut self.chunks {
            chunk.shrink_to_fit();
        }
        self.chunks.shrink_to_fit();
    }
}

#[cold]
#[inline(never)]
fn grow_chunk<T>(chunk: &mut Vec<Option<T>>) {
    let target = (chunk.capacity().saturating_mul(4)).clamp(FIRST_CHUNK_CAP, CHUNK_LEN);
    chunk.reserve_exact(target.saturating_sub(chunk.len()));
}

impl<T> Index<usize> for ChunkedSlots<T> {
    type Output = Option<T>;

    #[inline]
    fn index(&self, index: usize) -> &Self::Output {
        &self.chunks[index >> CHUNK_SHIFT][index & CHUNK_MASK]
    }
}

impl<T> IndexMut<usize> for ChunkedSlots<T> {
    #[inline]
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        &mut self.chunks[index >> CHUNK_SHIFT][index & CHUNK_MASK]
    }
}

impl<T> GrowthSlack for ChunkedSlots<T> {
    fn trim_growth_slack(&mut self) {
        self.chunks.trim_growth_slack();
        if let Some(last) = self.chunks.last_mut() {
            last.trim_growth_slack();
        }
    }
}
