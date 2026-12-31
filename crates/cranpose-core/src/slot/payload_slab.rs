use std::{any::Any, rc::Rc};

use super::checked_usize_to_u32;

const OWNED_CHUNK_SHIFT: u32 = 6;
const OWNED_CHUNK_CAP: usize = 1 << OWNED_CHUNK_SHIFT;
const OWNED_CHUNK_MASK: usize = OWNED_CHUNK_CAP - 1;
const INITIAL_OWNED_CHUNKS: usize = 16;
const INITIAL_FREE_CAP: usize = 64;

// Wrapper for an `Owned<T>` (`Rc<OwnedInner<T>>`) while its `PayloadRecord` is
// detached from a `PayloadStore` (for example in a retained movable subtree).
pub(crate) struct DetachedOwned(pub(crate) Rc<dyn Any>);

pub(crate) enum PayloadValue {
    Boxed(Box<dyn Any>),
    Owned(u32),
}

const _: () = assert!(
    size_of::<PayloadValue>() == size_of::<Box<dyn Any>>(),
    "PayloadValue must keep Box<dyn Any> size via niche optimization"
);

impl PayloadValue {
    pub(in crate::slot) fn boxed(value: Box<dyn Any>) -> Self {
        Self::Boxed(value)
    }

    pub(in crate::slot) fn expect_boxed_ref(&self) -> &dyn Any {
        match self {
            Self::Boxed(value) => value.as_ref(),
            Self::Owned(_) => panic!("detached payload record must hold a boxed value"),
        }
    }

    pub(in crate::slot) fn into_boxed(self) -> Box<dyn Any> {
        match self {
            Self::Boxed(value) => value,
            Self::Owned(_) => panic!("detached payload record must hold a boxed value"),
        }
    }
}

// Non-generic chunked pool storing `Owned<T>` values directly as `Rc<dyn Any>`,
// eliminating the redundant outer `Box<Owned<T>>` without per-type
// monomorphization or contiguous `Vec` growth reallocations.
#[derive(Default)]
pub(crate) struct PayloadSlabs {
    chunks: Vec<Vec<Option<Rc<dyn Any>>>>,
    free: Vec<u32>,
}

impl PayloadSlabs {
    pub(in crate::slot) fn insert_owned(&mut self, value: Rc<dyn Any>) -> PayloadValue {
        while let Some(slot) = self.free.pop() {
            let chunk = (slot as usize) >> OWNED_CHUNK_SHIFT;
            let index = (slot as usize) & OWNED_CHUNK_MASK;
            if let Some(entry @ None) = self.chunks.get_mut(chunk).and_then(|c| c.get_mut(index)) {
                *entry = Some(value);
                return PayloadValue::Owned(slot);
            }
        }
        let needs_chunk = self
            .chunks
            .last()
            .is_none_or(|chunk| chunk.len() >= OWNED_CHUNK_CAP);
        if needs_chunk {
            if self.chunks.is_empty() && self.chunks.capacity() == 0 {
                self.chunks.reserve(INITIAL_OWNED_CHUNKS);
            }
            self.chunks.push(Vec::with_capacity(OWNED_CHUNK_CAP));
        }
        let chunk_idx = self.chunks.len() - 1;
        let chunk = &mut self.chunks[chunk_idx];
        let in_chunk = chunk.len();
        let slot = checked_usize_to_u32(
            (chunk_idx << OWNED_CHUNK_SHIFT) | in_chunk,
            "owned payload slot",
        );
        chunk.push(Some(value));
        PayloadValue::Owned(slot)
    }

    #[inline]
    pub(in crate::slot) fn owned(&self, slot: u32) -> Option<&Rc<dyn Any>> {
        let chunk = (slot as usize) >> OWNED_CHUNK_SHIFT;
        let index = (slot as usize) & OWNED_CHUNK_MASK;
        self.chunks.get(chunk)?.get(index)?.as_ref()
    }

    pub(in crate::slot) fn take_owned(&mut self, slot: u32) -> Option<Rc<dyn Any>> {
        let chunk = (slot as usize) >> OWNED_CHUNK_SHIFT;
        let index = (slot as usize) & OWNED_CHUNK_MASK;
        let value = self.chunks.get_mut(chunk)?.get_mut(index)?.take()?;
        if self.free.is_empty() && self.free.capacity() == 0 {
            self.free.reserve(INITIAL_FREE_CAP);
        }
        self.free.push(slot);
        Some(value)
    }

    pub(in crate::slot) fn take_detached(&mut self, slot: u32) -> Option<Box<dyn Any>> {
        self.take_owned(slot)
            .map(|rc| Box::new(DetachedOwned(rc)) as Box<dyn Any>)
    }

    pub(in crate::slot) fn clear(&mut self) {
        self.chunks.clear();
        self.free.clear();
    }

    pub(in crate::slot) fn compact_with(
        &mut self,
        mut visit_slots: impl FnMut(&mut dyn FnMut(&mut PayloadValue)),
    ) {
        if !self.free.is_empty() {
            let mut dense: Vec<Vec<Option<Rc<dyn Any>>>> = Vec::new();
            let chunks = &mut self.chunks;
            visit_slots(&mut |value| {
                if let PayloadValue::Owned(slot) = value {
                    let chunk = (*slot as usize) >> OWNED_CHUNK_SHIFT;
                    let index = (*slot as usize) & OWNED_CHUNK_MASK;
                    if let Some(rc) = chunks
                        .get_mut(chunk)
                        .and_then(|c| c.get_mut(index))
                        .and_then(Option::take)
                    {
                        if dense.last().is_none_or(|c| c.len() >= OWNED_CHUNK_CAP) {
                            dense.push(Vec::with_capacity(OWNED_CHUNK_CAP));
                        }
                        let dst_chunk = dense.len() - 1;
                        let dst_index = dense[dst_chunk].len();
                        *slot = checked_usize_to_u32(
                            (dst_chunk << OWNED_CHUNK_SHIFT) | dst_index,
                            "owned payload slot",
                        );
                        dense[dst_chunk].push(Some(rc));
                    }
                }
            });
            self.chunks = dense;
            self.free = Vec::new();
        }
        self.chunks.shrink_to_fit();
        self.free.shrink_to_fit();
    }

    pub(in crate::slot) fn heap_bytes(&self) -> usize {
        let chunks_bytes: usize = self
            .chunks
            .iter()
            .map(|c| c.capacity() * size_of::<Option<Rc<dyn Any>>>())
            .sum();
        self.chunks.capacity() * size_of::<Vec<Option<Rc<dyn Any>>>>()
            + chunks_bytes
            + self.free.capacity() * size_of::<u32>()
    }
}
