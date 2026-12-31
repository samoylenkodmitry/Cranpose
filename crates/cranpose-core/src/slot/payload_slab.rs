use std::{
    any::{Any, TypeId},
    rc::Rc,
};

use super::{DeferredDrop, checked_usize_to_u32};
use crate::collections::growth_slack::GrowthSlack;

const OWNED_CHUNK_SHIFT: u32 = 6;
const OWNED_CHUNK_CAP: usize = 1 << OWNED_CHUNK_SHIFT;
const OWNED_CHUNK_MASK: usize = OWNED_CHUNK_CAP - 1;
const INITIAL_OWNED_CHUNKS: usize = 16;
const INITIAL_FREE_CAP: usize = 64;

#[cfg(target_pointer_width = "32")]
const TYPED_CHUNK_SHIFT: u32 = 8;
#[cfg(not(target_pointer_width = "32"))]
const TYPED_CHUNK_SHIFT: u32 = 10;

const TYPED_CHUNK_LEN: usize = 1 << TYPED_CHUNK_SHIFT;
const TYPED_CHUNK_MASK: usize = TYPED_CHUNK_LEN - 1;
const TYPED_FIRST_CHUNK_CAP: usize = 4;

// Bit 31 discriminates pooled slots without adding an enum tag byte:
// 0 => owned `Rc<dyn Any>` pool index;
// 1 => per-type `TypedPayloadSlab<T>` index (10 bits) + slot index (21 bits).
const TYPED_SLOT_TAG: u32 = 1 << 31;
const TYPED_SLAB_SHIFT: u32 = 21;
const TYPED_SLAB_MAX: usize = 1 << (31 - TYPED_SLAB_SHIFT);
const TYPED_SLOT_MASK: u32 = (1 << TYPED_SLAB_SHIFT) - 1;
const TYPED_MAX_CHUNKS: usize = ((TYPED_SLOT_MASK as usize) + 1) >> TYPED_CHUNK_SHIFT;
const OWNED_SLOT_MAX: usize = TYPED_SLOT_TAG as usize;

#[inline]
fn is_typed(raw: u32) -> bool {
    (raw & TYPED_SLOT_TAG) != 0
}

#[inline]
fn decode_typed(raw: u32) -> (usize, u32) {
    let payload = raw & !TYPED_SLOT_TAG;
    (
        (payload >> TYPED_SLAB_SHIFT) as usize,
        payload & TYPED_SLOT_MASK,
    )
}

#[inline]
#[expect(
    clippy::cast_possible_truncation,
    reason = "slab_idx < TYPED_SLAB_MAX and slot <= TYPED_SLOT_MASK"
)]
fn encode_typed(slab_idx: usize, slot: u32) -> u32 {
    TYPED_SLOT_TAG | ((slab_idx as u32) << TYPED_SLAB_SHIFT) | slot
}

enum TakeMode {
    Detach,
    Drop,
}

enum SlabOp {
    Take(u32, TakeMode),
    Compact,
    Trim,
}

enum SlabOpResult {
    None,
    Boxed(Box<dyn Any>),
    Remap(Vec<u32>),
}

type TypedSlabOpFn = fn(&mut dyn Any, SlabOp) -> SlabOpResult;

// Wrapper for an `Owned<T>` (`Rc<OwnedInner<T>>`) while its `PayloadRecord` is
// detached from a `PayloadStore` (for example in a retained movable subtree).
pub(crate) struct DetachedOwned(pub(crate) Rc<dyn Any>);

pub(crate) enum PayloadValue {
    Boxed(Box<dyn Any>),
    Pooled(u32),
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
            Self::Pooled(_) => panic!("detached payload record must hold a boxed value"),
        }
    }

    pub(in crate::slot) fn into_boxed(self) -> Box<dyn Any> {
        match self {
            Self::Boxed(value) => value,
            Self::Pooled(_) => panic!("detached payload record must hold a boxed value"),
        }
    }
}

struct TypedSlabEntry {
    type_id: TypeId,
    slab: Box<dyn Any>,
    op: TypedSlabOpFn,
    heap_bytes: fn(&dyn Any) -> usize,
}

struct TypedPayloadSlab<T> {
    chunks: Vec<Vec<Option<T>>>,
    free: Vec<u32>,
}

impl<T: 'static> TypedPayloadSlab<T> {
    fn new_boxed() -> Box<dyn Any> {
        Box::new(Self {
            chunks: Vec::new(),
            free: Vec::new(),
        })
    }

    #[inline]
    fn push_existing_tail(&mut self, value: T) -> Result<u32, T> {
        let chunk_idx = self.chunks.len().saturating_sub(1);
        if let Some(chunk) = self.chunks.last_mut()
            && chunk.len() < TYPED_CHUNK_LEN
        {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "chunk_idx < TYPED_MAX_CHUNKS and chunk.len() < TYPED_CHUNK_LEN"
            )]
            let slot = ((chunk_idx << TYPED_CHUNK_SHIFT) | chunk.len()) as u32;
            chunk.push(Some(value));
            return Ok(slot);
        }
        Err(value)
    }

    #[inline]
    fn insert(&mut self, value: T) -> Result<u32, T> {
        if self.free.is_empty() {
            match self.push_existing_tail(value) {
                Ok(slot) => return Ok(slot),
                Err(value) => return self.insert_slow(value),
            }
        }
        self.insert_slow(value)
    }

    #[cold]
    #[inline(never)]
    fn insert_slow(&mut self, value: T) -> Result<u32, T> {
        while let Some(slot) = self.free.pop() {
            let chunk = (slot as usize) >> TYPED_CHUNK_SHIFT;
            let index = (slot as usize) & TYPED_CHUNK_MASK;
            if let Some(entry @ None) = self.chunks.get_mut(chunk).and_then(|c| c.get_mut(index)) {
                *entry = Some(value);
                return Ok(slot);
            }
        }
        let value = match self.push_existing_tail(value) {
            Ok(slot) => return Ok(slot),
            Err(value) => value,
        };
        let next_idx = self.chunks.len();
        if next_idx >= TYPED_MAX_CHUNKS {
            return Err(value);
        }
        let cap = if next_idx == 0 {
            TYPED_FIRST_CHUNK_CAP
        } else {
            TYPED_CHUNK_LEN
        };
        let mut chunk = Vec::with_capacity(cap);
        chunk.push(Some(value));
        self.chunks.push(chunk);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "next_idx < TYPED_MAX_CHUNKS fits TYPED_SLOT_MASK"
        )]
        Ok((next_idx << TYPED_CHUNK_SHIFT) as u32)
    }

    #[inline]
    fn slot_ref(&self, slot: u32) -> Option<&T> {
        self.chunks
            .get((slot as usize) >> TYPED_CHUNK_SHIFT)?
            .get((slot as usize) & TYPED_CHUNK_MASK)?
            .as_ref()
    }

    #[inline]
    fn slot_mut(&mut self, slot: u32) -> Option<&mut T> {
        self.chunks
            .get_mut((slot as usize) >> TYPED_CHUNK_SHIFT)?
            .get_mut((slot as usize) & TYPED_CHUNK_MASK)?
            .as_mut()
    }

    fn run_op(slab: &mut dyn Any, op: SlabOp) -> SlabOpResult {
        let Some(this) = slab.downcast_mut::<Self>() else {
            return SlabOpResult::None;
        };
        match op {
            SlabOp::Take(slot, mode) => {
                let chunk = (slot as usize) >> TYPED_CHUNK_SHIFT;
                let index = (slot as usize) & TYPED_CHUNK_MASK;
                let Some(value) = this
                    .chunks
                    .get_mut(chunk)
                    .and_then(|c| c.get_mut(index))
                    .and_then(Option::take)
                else {
                    return SlabOpResult::None;
                };
                if this.free.is_empty() && this.free.capacity() == 0 {
                    this.free.reserve(INITIAL_FREE_CAP);
                }
                this.free.push(slot);
                match mode {
                    TakeMode::Detach => SlabOpResult::Boxed(Box::new(value)),
                    TakeMode::Drop if std::mem::needs_drop::<T>() => {
                        SlabOpResult::Boxed(Box::new(value))
                    }
                    TakeMode::Drop => SlabOpResult::None,
                }
            }
            SlabOp::Compact => this
                .compact_remap()
                .map_or(SlabOpResult::None, SlabOpResult::Remap),
            SlabOp::Trim => {
                this.chunks.trim_growth_slack();
                if let Some(last) = this.chunks.last_mut() {
                    last.trim_growth_slack();
                }
                this.free.trim_growth_slack();
                SlabOpResult::None
            }
        }
    }

    fn compact_remap(&mut self) -> Option<Vec<u32>> {
        if self.free.is_empty() {
            for chunk in &mut self.chunks {
                chunk.shrink_to_fit();
            }
            self.chunks.shrink_to_fit();
            self.free.shrink_to_fit();
            return None;
        }
        let total_slots = self
            .chunks
            .len()
            .saturating_sub(1)
            .saturating_mul(TYPED_CHUNK_LEN)
            + self.chunks.last().map_or(0, Vec::len);
        let mut dense: Vec<Vec<Option<T>>> = Vec::new();
        let mut remap = vec![u32::MAX; total_slots];
        for (chunk_idx, chunk) in self.chunks.iter_mut().enumerate() {
            let base = chunk_idx << TYPED_CHUNK_SHIFT;
            for (in_chunk, entry) in chunk.iter_mut().enumerate() {
                let Some(value) = entry.take() else {
                    continue;
                };
                if dense.last().is_none_or(|c| c.len() >= TYPED_CHUNK_LEN) {
                    dense.push(Vec::with_capacity(TYPED_CHUNK_LEN));
                }
                let dst_chunk = dense.len() - 1;
                let dst_index = dense[dst_chunk].len();
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "dense slot count cannot exceed original TYPED_SLOT_MASK bound"
                )]
                let new_slot = ((dst_chunk << TYPED_CHUNK_SHIFT) | dst_index) as u32;
                remap[base | in_chunk] = new_slot;
                dense[dst_chunk].push(Some(value));
            }
        }
        if let Some(last) = dense.last_mut() {
            last.shrink_to_fit();
        }
        dense.shrink_to_fit();
        self.chunks = dense;
        self.free = Vec::new();
        Some(remap)
    }

    fn heap_bytes_erased(slab: &dyn Any) -> usize {
        let Some(this) = slab.downcast_ref::<Self>() else {
            return 0;
        };
        let chunks_bytes: usize = this
            .chunks
            .iter()
            .map(|c| c.capacity() * size_of::<Option<T>>())
            .sum();
        this.chunks.capacity() * size_of::<Vec<Option<T>>>()
            + chunks_bytes
            + this.free.capacity() * size_of::<u32>()
    }
}

#[cold]
#[inline(never)]
fn box_overflow<T: 'static>(value: T) -> PayloadValue {
    PayloadValue::Boxed(Box::new(value))
}

// Chunked pools for slot payloads:
// - `chunks`/`free` store `Owned<T>` values directly as `Rc<dyn Any>`,
//   eliminating the redundant outer `Box<Owned<T>>`.
// - `typed` stores homogeneous value payloads (such as composable parameter
//   state) inline in per-type chunked slabs, eliminating per-slot heap
//   allocations.
#[derive(Default)]
pub(crate) struct PayloadSlabs {
    chunks: Vec<Vec<Option<Rc<dyn Any>>>>,
    free: Vec<u32>,
    typed: Vec<TypedSlabEntry>,
    last_typed: Option<(TypeId, u16)>,
}

impl PayloadSlabs {
    pub(in crate::slot) fn insert_owned(&mut self, value: Rc<dyn Any>) -> PayloadValue {
        while let Some(slot) = self.free.pop() {
            let chunk = (slot as usize) >> OWNED_CHUNK_SHIFT;
            let index = (slot as usize) & OWNED_CHUNK_MASK;
            if let Some(entry @ None) = self.chunks.get_mut(chunk).and_then(|c| c.get_mut(index)) {
                *entry = Some(value);
                return PayloadValue::Pooled(slot);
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
        let raw_index = (chunk_idx << OWNED_CHUNK_SHIFT) | in_chunk;
        assert!(
            raw_index < OWNED_SLOT_MAX,
            "owned payload slot overflow: {raw_index}"
        );
        let slot = checked_usize_to_u32(raw_index, "owned payload slot");
        chunk.push(Some(value));
        PayloadValue::Pooled(slot)
    }

    #[inline]
    pub(in crate::slot) fn insert_typed<T: 'static>(&mut self, value: T) -> PayloadValue {
        let type_id = TypeId::of::<T>();
        let slab_idx = match self.last_typed {
            Some((cached_id, idx)) if cached_id == type_id => idx as usize,
            _ => match self.find_or_push_typed_slab(
                type_id,
                TypedPayloadSlab::<T>::new_boxed,
                TypedPayloadSlab::<T>::run_op,
                TypedPayloadSlab::<T>::heap_bytes_erased,
            ) {
                Some(idx) => idx,
                None => return box_overflow(value),
            },
        };
        let Some(slab) = self
            .typed
            .get_mut(slab_idx)
            .and_then(|entry| entry.slab.downcast_mut::<TypedPayloadSlab<T>>())
        else {
            return box_overflow(value);
        };
        match slab.insert(value) {
            Ok(slot) => PayloadValue::Pooled(encode_typed(slab_idx, slot)),
            Err(value) => box_overflow(value),
        }
    }

    #[cold]
    #[inline(never)]
    fn find_or_push_typed_slab(
        &mut self,
        type_id: TypeId,
        make: fn() -> Box<dyn Any>,
        op: TypedSlabOpFn,
        heap_bytes: fn(&dyn Any) -> usize,
    ) -> Option<usize> {
        if let Some(idx) = self.typed.iter().position(|entry| entry.type_id == type_id) {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "typed slab index is bounded by TYPED_SLAB_MAX (< u16::MAX)"
            )]
            {
                self.last_typed = Some((type_id, idx as u16));
            }
            return Some(idx);
        }
        if self.typed.len() >= TYPED_SLAB_MAX {
            return None;
        }
        let idx = self.typed.len();
        self.typed.push(TypedSlabEntry {
            type_id,
            slab: make(),
            op,
            heap_bytes,
        });
        #[expect(
            clippy::cast_possible_truncation,
            reason = "typed slab index is bounded by TYPED_SLAB_MAX (< u16::MAX)"
        )]
        {
            self.last_typed = Some((type_id, idx as u16));
        }
        Some(idx)
    }

    #[inline]
    pub(in crate::slot) fn owned(&self, slot: u32) -> Option<&Rc<dyn Any>> {
        if is_typed(slot) {
            return None;
        }
        let chunk = (slot as usize) >> OWNED_CHUNK_SHIFT;
        let index = (slot as usize) & OWNED_CHUNK_MASK;
        self.chunks.get(chunk)?.get(index)?.as_ref()
    }

    #[inline]
    pub(in crate::slot) fn typed_ref<T: 'static>(&self, raw: u32) -> Option<&T> {
        if !is_typed(raw) {
            return None;
        }
        let (slab_idx, slot) = decode_typed(raw);
        self.typed
            .get(slab_idx)?
            .slab
            .downcast_ref::<TypedPayloadSlab<T>>()?
            .slot_ref(slot)
    }

    #[inline]
    pub(in crate::slot) fn typed_mut<T: 'static>(&mut self, raw: u32) -> Option<&mut T> {
        if !is_typed(raw) {
            return None;
        }
        let (slab_idx, slot) = decode_typed(raw);
        self.typed
            .get_mut(slab_idx)?
            .slab
            .downcast_mut::<TypedPayloadSlab<T>>()?
            .slot_mut(slot)
    }

    pub(in crate::slot) fn take_owned(&mut self, slot: u32) -> Option<Rc<dyn Any>> {
        if is_typed(slot) {
            return None;
        }
        let chunk = (slot as usize) >> OWNED_CHUNK_SHIFT;
        let index = (slot as usize) & OWNED_CHUNK_MASK;
        let value = self.chunks.get_mut(chunk)?.get_mut(index)?.take()?;
        if self.free.is_empty() && self.free.capacity() == 0 {
            self.free.reserve(INITIAL_FREE_CAP);
        }
        self.free.push(slot);
        Some(value)
    }

    pub(in crate::slot) fn take_drop(&mut self, raw: u32) -> Option<DeferredDrop> {
        if !is_typed(raw) {
            return self.take_owned(raw).map(DeferredDrop::owned);
        }
        let (slab_idx, slot) = decode_typed(raw);
        let entry = self.typed.get_mut(slab_idx)?;
        match (entry.op)(entry.slab.as_mut(), SlabOp::Take(slot, TakeMode::Drop)) {
            SlabOpResult::Boxed(value) => Some(DeferredDrop::payload(value)),
            _ => None,
        }
    }

    pub(in crate::slot) fn take_detached(&mut self, raw: u32) -> Option<Box<dyn Any>> {
        if !is_typed(raw) {
            return self
                .take_owned(raw)
                .map(|rc| Box::new(DetachedOwned(rc)) as Box<dyn Any>);
        }
        let (slab_idx, slot) = decode_typed(raw);
        let entry = self.typed.get_mut(slab_idx)?;
        match (entry.op)(entry.slab.as_mut(), SlabOp::Take(slot, TakeMode::Detach)) {
            SlabOpResult::Boxed(value) => Some(value),
            _ => None,
        }
    }

    pub(in crate::slot) fn clear(&mut self) {
        self.chunks.clear();
        self.free.clear();
        self.typed.clear();
        self.last_typed = None;
    }

    pub(in crate::slot) fn compact_with(
        &mut self,
        mut visit_slots: impl FnMut(&mut dyn FnMut(&mut PayloadValue)),
    ) {
        let typed_remaps: Vec<Option<Vec<u32>>> = self
            .typed
            .iter_mut()
            .map(
                |entry| match (entry.op)(entry.slab.as_mut(), SlabOp::Compact) {
                    SlabOpResult::Remap(map) => Some(map),
                    _ => None,
                },
            )
            .collect();
        let compact_owned = !self.free.is_empty();
        let compact_typed = typed_remaps.iter().any(Option::is_some);
        if compact_owned || compact_typed {
            let mut dense: Vec<Vec<Option<Rc<dyn Any>>>> = Vec::new();
            let chunks = &mut self.chunks;
            visit_slots(&mut |value| {
                let PayloadValue::Pooled(raw) = value else {
                    return;
                };
                if is_typed(*raw) {
                    let (slab_idx, slot) = decode_typed(*raw);
                    if let Some(Some(map)) = typed_remaps.get(slab_idx)
                        && let Some(&new_slot) = map.get(slot as usize)
                        && new_slot != u32::MAX
                    {
                        *raw = encode_typed(slab_idx, new_slot);
                    }
                    return;
                }
                if !compact_owned {
                    return;
                }
                let chunk = (*raw as usize) >> OWNED_CHUNK_SHIFT;
                let index = (*raw as usize) & OWNED_CHUNK_MASK;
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
                    *raw = checked_usize_to_u32(
                        (dst_chunk << OWNED_CHUNK_SHIFT) | dst_index,
                        "owned payload slot",
                    );
                    dense[dst_chunk].push(Some(rc));
                }
            });
            if compact_owned {
                self.chunks = dense;
                self.free = Vec::new();
            }
        }
        self.chunks.shrink_to_fit();
        self.free.shrink_to_fit();
        self.typed.shrink_to_fit();
    }

    pub(in crate::slot) fn trim_growth_slack(&mut self) {
        self.chunks.trim_growth_slack();
        self.free.trim_growth_slack();
        self.typed.trim_growth_slack();
        for entry in &mut self.typed {
            let _ = (entry.op)(entry.slab.as_mut(), SlabOp::Trim);
        }
    }

    pub(in crate::slot) fn heap_bytes(&self) -> usize {
        let chunks_bytes: usize = self
            .chunks
            .iter()
            .map(|c| c.capacity() * size_of::<Option<Rc<dyn Any>>>())
            .sum();
        let typed_bytes: usize = self
            .typed
            .iter()
            .map(|entry| (entry.heap_bytes)(entry.slab.as_ref()))
            .sum();
        self.chunks.capacity() * size_of::<Vec<Option<Rc<dyn Any>>>>()
            + chunks_bytes
            + self.free.capacity() * size_of::<u32>()
            + self.typed.capacity() * size_of::<TypedSlabEntry>()
            + typed_bytes
    }
}
