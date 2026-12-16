use std::any::{Any, TypeId};

use smallvec::SmallVec;

// Fixed progressive chunk capacities avoid both tiny-table over-allocation and
// chunk-0 reallocations/copies as a slot table grows.
#[cfg(target_pointer_width = "64")]
const CHUNK_CAP: usize = 256;
#[cfg(not(target_pointer_width = "64"))]
const CHUNK_CAP: usize = 64;

const INITIAL_SLAB_LIST_CAP: usize = 8;

#[inline]
const fn chunk_cap(chunk_idx: u16) -> usize {
    match chunk_idx {
        0 => 8,
        1 => 32,
        #[cfg(target_pointer_width = "64")]
        2 => 128,
        _ => CHUNK_CAP,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PayloadSlot {
    slab: u16,
    chunk: u16,
    slot: u16,
}

pub(crate) enum PayloadValue {
    Boxed(Box<dyn Any>),
    Slab(PayloadSlot),
}

impl PayloadValue {
    pub(in crate::slot) fn boxed(value: Box<dyn Any>) -> Self {
        Self::Boxed(value)
    }

    pub(in crate::slot) fn expect_boxed_ref(&self) -> &dyn Any {
        match self {
            Self::Boxed(value) => value.as_ref(),
            Self::Slab(_) => panic!("detached payload record must hold a boxed value"),
        }
    }

    pub(in crate::slot) fn into_boxed(self) -> Box<dyn Any> {
        match self {
            Self::Boxed(value) => value,
            Self::Slab(_) => panic!("detached payload record must hold a boxed value"),
        }
    }
}

struct PayloadChunk<T> {
    slots: Vec<Option<T>>,
    free: SmallVec<[u16; 8]>,
    cursor: u16,
    live: u16,
}

impl<T> PayloadChunk<T> {
    fn with_capacity(cap: usize) -> Self {
        let mut slots = Vec::with_capacity(cap);
        slots.resize_with(cap, || None);
        Self {
            slots,
            free: SmallVec::new(),
            cursor: 0,
            live: 0,
        }
    }

    fn is_reclaimed(&self) -> bool {
        self.live == 0 && self.slots.is_empty()
    }

    fn is_full(&self) -> bool {
        !self.is_reclaimed() && self.free.is_empty() && usize::from(self.cursor) >= self.slots.len()
    }

    fn has_room(&self) -> bool {
        !self.is_full()
    }

    fn allocate_slots(&mut self, cap: usize) {
        let mut slots = Vec::with_capacity(cap);
        slots.resize_with(cap, || None);
        self.slots = slots;
    }

    fn heap_bytes(&self) -> usize {
        let free_bytes = if self.free.spilled() {
            self.free.capacity() * size_of::<u16>()
        } else {
            0
        };
        self.slots.capacity() * size_of::<Option<T>>() + free_bytes
    }
}

#[inline(never)]
fn write_empty_slot<T>(entry: &mut Option<T>, make: impl FnOnce() -> T) {
    *entry = Some(make());
}

struct TypedPayloadSlab<T: 'static> {
    chunks: SmallVec<[PayloadChunk<T>; 1]>,
    non_full: SmallVec<[u16; 4]>,
}

impl<T: 'static> TypedPayloadSlab<T> {
    fn new() -> Self {
        Self {
            chunks: SmallVec::new(),
            non_full: SmallVec::new(),
        }
    }

    fn reserve_slot(&mut self, slab_id: u16) -> Option<(PayloadSlot, &mut Option<T>)> {
        let chunk_idx = self.acquire_non_full_chunk()?;
        let chunk = &mut self.chunks[usize::from(chunk_idx)];
        if chunk.is_reclaimed() {
            chunk.allocate_slots(chunk_cap(chunk_idx));
        }
        let slot_idx = if let Some(slot) = chunk.free.pop() {
            slot
        } else {
            let slot = chunk.cursor;
            chunk.cursor += 1;
            slot
        };
        chunk.live += 1;
        if chunk.is_full() {
            self.non_full.pop();
        }
        let slot = PayloadSlot {
            slab: slab_id,
            chunk: chunk_idx,
            slot: slot_idx,
        };
        Some((slot, &mut chunk.slots[usize::from(slot_idx)]))
    }

    fn acquire_non_full_chunk(&mut self) -> Option<u16> {
        while let Some(&chunk_idx) = self.non_full.last() {
            let chunk = &self.chunks[usize::from(chunk_idx)];
            if chunk.has_room() {
                return Some(chunk_idx);
            }
            self.non_full.pop();
        }
        let chunk_idx = u16::try_from(self.chunks.len()).ok()?;
        let cap = chunk_cap(chunk_idx);
        self.chunks.push(PayloadChunk::with_capacity(cap));
        self.non_full.push(chunk_idx);
        Some(chunk_idx)
    }

    #[inline]
    fn get(&self, slot: PayloadSlot) -> Option<&T> {
        self.chunks
            .get(usize::from(slot.chunk))?
            .slots
            .get(usize::from(slot.slot))?
            .as_ref()
    }

    #[inline]
    fn slot_mut(&mut self, slot: PayloadSlot) -> Option<&mut T> {
        self.chunks
            .get_mut(usize::from(slot.chunk))?
            .slots
            .get_mut(usize::from(slot.slot))?
            .as_mut()
    }

    fn remove(&mut self, slot: PayloadSlot) -> Option<T> {
        let chunk = self.chunks.get_mut(usize::from(slot.chunk))?;
        let was_full = chunk.is_full();
        let value = chunk.slots.get_mut(usize::from(slot.slot))?.take()?;
        chunk.live -= 1;
        if chunk.live == 0 {
            if slot.chunk != 0 {
                chunk.slots = Vec::new();
            }
            chunk.free.clear();
            chunk.cursor = 0;
            if was_full {
                self.non_full.push(slot.chunk);
            }
        } else {
            chunk.free.push(slot.slot);
            if was_full {
                self.non_full.push(slot.chunk);
            }
        }
        Some(value)
    }
}

trait ErasedPayloadSlab {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    fn take_boxed(&mut self, slot: PayloadSlot) -> Option<Box<dyn Any>>;
    fn take_deferred_drop_boxed(&mut self, slot: PayloadSlot) -> Option<Box<dyn Any>>;
    fn compact(&mut self);
    fn heap_bytes(&self) -> usize;
}

impl<T: 'static> ErasedPayloadSlab for TypedPayloadSlab<T> {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn take_boxed(&mut self, slot: PayloadSlot) -> Option<Box<dyn Any>> {
        self.remove(slot)
            .map(|value| Box::new(value) as Box<dyn Any>)
    }

    fn take_deferred_drop_boxed(&mut self, slot: PayloadSlot) -> Option<Box<dyn Any>> {
        let value = self.remove(slot)?;
        if std::mem::needs_drop::<T>() {
            Some(Box::new(value) as Box<dyn Any>)
        } else {
            None
        }
    }

    fn compact(&mut self) {
        while self.chunks.last().is_some_and(|chunk| chunk.live == 0) {
            self.chunks.pop();
        }
        let len = self.chunks.len();
        self.non_full.retain(|idx| {
            let i = usize::from(*idx);
            i < len && self.chunks[i].has_room()
        });
        for chunk in &mut self.chunks {
            if chunk.live == 0 {
                chunk.slots = Vec::new();
                chunk.free = SmallVec::new();
                chunk.cursor = 0;
            } else if chunk.free.spilled() {
                chunk.free.shrink_to_fit();
            }
        }
        if self.chunks.spilled() {
            self.chunks.shrink_to_fit();
        }
        if self.non_full.spilled() {
            self.non_full.shrink_to_fit();
        }
    }

    fn heap_bytes(&self) -> usize {
        let chunks_bytes = if self.chunks.spilled() {
            self.chunks.capacity() * size_of::<PayloadChunk<T>>()
        } else {
            0
        };
        let non_full_bytes = if self.non_full.spilled() {
            self.non_full.capacity() * size_of::<u16>()
        } else {
            0
        };
        chunks_bytes
            + non_full_bytes
            + self
                .chunks
                .iter()
                .map(PayloadChunk::heap_bytes)
                .sum::<usize>()
    }
}

#[derive(Default)]
pub(crate) struct PayloadSlabs {
    slabs: Vec<(TypeId, Box<dyn ErasedPayloadSlab>)>,
    last: Option<(TypeId, u16)>,
}

impl PayloadSlabs {
    pub(in crate::slot) fn insert_with<T: 'static>(
        &mut self,
        make: impl FnOnce() -> T,
    ) -> PayloadValue {
        let Some(slab_id) = self.slab_id_for::<T>() else {
            return PayloadValue::Boxed(Box::new(make()));
        };
        let Some(slab) = self.slabs[usize::from(slab_id)]
            .1
            .as_any_mut()
            .downcast_mut::<TypedPayloadSlab<T>>()
        else {
            return PayloadValue::Boxed(Box::new(make()));
        };
        match slab.reserve_slot(slab_id) {
            Some((slot, entry)) => {
                write_empty_slot(entry, make);
                PayloadValue::Slab(slot)
            }
            None => PayloadValue::Boxed(Box::new(make())),
        }
    }

    fn slab_id_for<T: 'static>(&mut self) -> Option<u16> {
        let type_id = TypeId::of::<T>();
        if let Some((cached_type, slab_id)) = self.last
            && cached_type == type_id
        {
            return Some(slab_id);
        }
        if let Some(pos) = self.slabs.iter().position(|(ty, _)| *ty == type_id) {
            let slab_id = u16::try_from(pos).ok()?;
            self.last = Some((type_id, slab_id));
            return Some(slab_id);
        }
        let slab_id = u16::try_from(self.slabs.len()).ok()?;
        if self.slabs.is_empty() {
            self.slabs.reserve_exact(INITIAL_SLAB_LIST_CAP);
        }
        self.slabs
            .push((type_id, Box::new(TypedPayloadSlab::<T>::new())));
        self.last = Some((type_id, slab_id));
        Some(slab_id)
    }

    #[inline]
    pub(in crate::slot) fn get<T: 'static>(&self, slot: PayloadSlot) -> Option<&T> {
        self.slabs
            .get(usize::from(slot.slab))?
            .1
            .as_any()
            .downcast_ref::<TypedPayloadSlab<T>>()?
            .get(slot)
    }

    #[inline]
    pub(in crate::slot) fn slot_mut<T: 'static>(&mut self, slot: PayloadSlot) -> Option<&mut T> {
        self.slabs
            .get_mut(usize::from(slot.slab))?
            .1
            .as_any_mut()
            .downcast_mut::<TypedPayloadSlab<T>>()?
            .slot_mut(slot)
    }

    pub(in crate::slot) fn take_boxed(&mut self, slot: PayloadSlot) -> Option<Box<dyn Any>> {
        self.slabs
            .get_mut(usize::from(slot.slab))?
            .1
            .take_boxed(slot)
    }

    pub(in crate::slot) fn take_deferred_drop_boxed(
        &mut self,
        slot: PayloadSlot,
    ) -> Option<Box<dyn Any>> {
        self.slabs
            .get_mut(usize::from(slot.slab))?
            .1
            .take_deferred_drop_boxed(slot)
    }

    pub(in crate::slot) fn clear(&mut self) {
        self.slabs.clear();
        self.last = None;
    }

    pub(in crate::slot) fn compact(&mut self) {
        for (_, slab) in &mut self.slabs {
            slab.compact();
        }
        self.slabs.shrink_to_fit();
    }

    pub(in crate::slot) fn heap_bytes(&self) -> usize {
        self.slabs.capacity() * size_of::<(TypeId, Box<dyn ErasedPayloadSlab>)>()
            + self
                .slabs
                .iter()
                .map(|(_, slab)| slab.heap_bytes())
                .sum::<usize>()
    }
}
