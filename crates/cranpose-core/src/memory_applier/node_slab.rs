use std::{
    any::{Any, TypeId},
    mem::size_of,
};

use crate::{Node, NodeId, RecyclePools, stable_index::StableIndex};

#[cfg(target_pointer_width = "32")]
const SLAB_CHUNK_LEN: usize = 64;
#[cfg(not(target_pointer_width = "32"))]
const SLAB_CHUNK_LEN: usize = 256;
const FIRST_CHUNK_CAP: usize = 8;
const BOXED_SLAB: u8 = u8::MAX - 2;
const LENT_SLAB: u8 = u8::MAX - 1;
const EMPTY_SLAB: u8 = u8::MAX;
const MAX_SLAB_INDEX: u32 = (1 << 24) - 1;

// One 4-byte location stored directly in `StableIndex`: top 8 bits hold the
// slab id (`0..BOXED_SLAB`), `BOXED_SLAB`, `LENT_SLAB`, or `EMPTY_SLAB`; low
// 24 bits hold the slot index inside that slab or the boxed table so primary
// slab (`0`) slots carry their raw index with no shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DenseSlot(u32);

const _: () = assert!(size_of::<DenseSlot>() == 4, "DenseSlot stays 4 B");

impl Default for DenseSlot {
    #[inline]
    fn default() -> Self {
        Self::EMPTY
    }
}

impl DenseSlot {
    pub(crate) const EMPTY: Self = Self((EMPTY_SLAB as u32) << 24);
    pub(crate) const LENT: Self = Self((LENT_SLAB as u32) << 24);

    #[inline]
    pub(crate) const fn boxed(index: u32) -> Self {
        assert!(index <= MAX_SLAB_INDEX, "boxed slot index overflow");
        Self(((BOXED_SLAB as u32) << 24) | index)
    }

    #[inline]
    pub(crate) const fn slab(slab: u8, index: u32) -> Self {
        debug_assert!(slab < BOXED_SLAB, "slab id collides with sentinel");
        assert!(index <= MAX_SLAB_INDEX, "slab slot index overflow");
        Self(((slab as u32) << 24) | index)
    }

    #[inline]
    pub(crate) const fn slab_byte(self) -> u8 {
        (self.0 >> 24) as u8
    }

    #[inline]
    pub(crate) const fn primary_index(self) -> Option<u32> {
        if self.0 <= MAX_SLAB_INDEX {
            Some(self.0)
        } else {
            None
        }
    }

    #[inline]
    pub(crate) const fn is_empty(self) -> bool {
        self.0 == Self::EMPTY.0
    }

    #[inline]
    pub(crate) const fn is_lent(self) -> bool {
        self.0 == Self::LENT.0
    }

    #[inline]
    pub(crate) const fn is_live(self) -> bool {
        self.0 < ((LENT_SLAB as u32) << 24)
    }

    #[inline]
    pub(crate) const fn is_boxed(self) -> bool {
        self.slab_byte() == BOXED_SLAB
    }

    #[inline]
    pub(crate) const fn slab_id(self) -> Option<u8> {
        let slab = self.slab_byte();
        if slab < BOXED_SLAB { Some(slab) } else { None }
    }

    #[inline]
    pub(crate) const fn index(self) -> u32 {
        self.0 & MAX_SLAB_INDEX
    }
}

// A recycled node shell held in a `RecyclePool`: either a heap-boxed node or
// an in-place slot inside a concrete `TypedSlab<N>`.
pub(crate) enum PooledShell {
    Boxed(Box<dyn Node>),
    Slab { slab: u8, index: u32 },
}

#[derive(Clone, Copy, Default)]
struct ChunkMeta {
    cursor: u16,
    occupied: u16,
}

fn allocated_chunk<N>() -> Box<[Option<N>; SLAB_CHUNK_LEN]> {
    let mut slots = Vec::with_capacity(SLAB_CHUNK_LEN);
    slots.resize_with(SLAB_CHUNK_LEN, || None);
    slots
        .into_boxed_slice()
        .try_into()
        .ok()
        .expect("slab chunk has SLAB_CHUNK_LEN slots")
}

fn allocated_small_chunk<N>(len: usize) -> Box<[Option<N>]> {
    let mut slots = Vec::with_capacity(len);
    slots.resize_with(len, || None);
    slots.into_boxed_slice()
}

#[cold]
#[inline(never)]
fn remove_chunk_free_slots(
    chunk_index: usize,
    chunks_len: usize,
    free_slots: &mut Vec<u32>,
    active_chunk: &mut Option<usize>,
    empty_chunks: &mut Vec<usize>,
) {
    let chunk_len = u32::try_from(SLAB_CHUNK_LEN).expect("slab chunk length fits u32");
    let start = u32::try_from(chunk_index).expect("slab chunk index fits u32") * chunk_len;
    let end = start + chunk_len;
    free_slots.retain(|&slot| slot < start || slot >= end);
    if *active_chunk == Some(chunk_index) {
        *active_chunk = None;
    }
    if chunk_index + 1 < chunks_len {
        empty_chunks.push(chunk_index);
    }
}

#[cold]
#[inline(never)]
fn trim_slab_after_pop(
    chunks_len: usize,
    free_slots: &mut Vec<u32>,
    active_chunk: &mut Option<usize>,
    empty_chunks: &mut Vec<usize>,
) {
    let limit = u32::try_from(chunks_len * SLAB_CHUNK_LEN).expect("slab limit fits u32");
    free_slots.retain(|&slot| slot < limit);
    empty_chunks.retain(|&chunk| chunk < chunks_len);
    if active_chunk.is_some_and(|active| active >= chunks_len) {
        *active_chunk = None;
    }
}

pub(crate) struct TypedSlab<N: Node + 'static> {
    chunks: Vec<Option<Box<[Option<N>; SLAB_CHUNK_LEN]>>>,
    // Chunk 0 while it holds fewer than `SLAB_CHUNK_LEN` slots (`8 -> 32 -> 128`
    // on 64-bit, `8 -> 32` on 32-bit); emptied once promoted into `chunks[0]`,
    // keeping steady-state lookups on fixed-size `chunks` with no extra check.
    first_small: Box<[Option<N>]>,
    meta: Vec<ChunkMeta>,
    empty_chunks: Vec<usize>,
    free_slots: Vec<u32>,
    active_chunk: Option<usize>,
}

impl<N: Node + 'static> Default for TypedSlab<N> {
    fn default() -> Self {
        Self {
            chunks: Vec::new(),
            first_small: Box::default(),
            meta: Vec::new(),
            empty_chunks: Vec::new(),
            free_slots: Vec::new(),
            active_chunk: None,
        }
    }
}

// `slot` is an exclusive `&mut Option<N>` parameter, so LLVM's `noalias`
// lets LLVM construct `init()` directly into `*slot` with no stack
// copy and no post-call drop check.
#[inline(never)]
fn write_empty_slot<N>(slot: &mut Option<N>, init: impl FnOnce() -> N) -> &mut N {
    if slot.is_none() {
        *slot = Some(init());
    }
    slot.as_mut().expect("just initialized slot")
}

impl<N: Node + 'static> TypedSlab<N> {
    #[inline]
    pub(crate) fn alloc_with(
        &mut self,
        init: impl FnOnce() -> N,
        after: impl FnOnce(&mut N),
    ) -> u32 {
        if let Some(index) = self.free_slots.pop() {
            let idx = index as usize;
            let chunk_index = idx / SLAB_CHUNK_LEN;
            let offset = idx % SLAB_CHUNK_LEN;
            self.meta[chunk_index].occupied += 1;
            let slot = if let Some(Some(chunk)) = self.chunks.get_mut(chunk_index) {
                &mut chunk[offset]
            } else {
                &mut self.first_small[offset]
            };
            let node = write_empty_slot(slot, init);
            after(node);
            return index;
        }

        let (index, slot) = self.alloc_fresh_slot();
        let node = write_empty_slot(slot, init);
        after(node);
        index
    }

    #[inline]
    fn alloc_fresh_slot(&mut self) -> (u32, &mut Option<N>) {
        if let Some(index) = self.active_chunk
            && self.chunks.get(index).is_some_and(Option::is_some)
        {
            let offset = usize::from(self.meta[index].cursor);
            if offset < SLAB_CHUNK_LEN {
                self.meta[index].cursor += 1;
                self.meta[index].occupied += 1;
                let slot_index =
                    u32::try_from(index * SLAB_CHUNK_LEN + offset).expect("slab slot overflow");
                let chunk = self.chunks[index]
                    .as_deref_mut()
                    .expect("active chunk present");
                return (slot_index, &mut chunk[offset]);
            }
        }
        self.alloc_fresh_slot_slow()
    }

    #[cold]
    #[inline(never)]
    fn alloc_fresh_slot_slow(&mut self) -> (u32, &mut Option<N>) {
        if self.chunks.is_empty() {
            if self.first_small.is_empty() {
                self.first_small = allocated_small_chunk(FIRST_CHUNK_CAP);
                self.meta.push(ChunkMeta::default());
                self.active_chunk = Some(0);
            }
            let offset = usize::from(self.meta[0].cursor);
            self.meta[0].cursor += 1;
            self.meta[0].occupied += 1;
            let slot_index = u32::try_from(offset).expect("slab slot overflow");
            if offset >= self.first_small.len() {
                let target = (self.first_small.len() * 4).clamp(FIRST_CHUNK_CAP, SLAB_CHUNK_LEN);
                if target < SLAB_CHUNK_LEN {
                    self.grow_first_small(target);
                } else {
                    self.promote_first_small();
                    let chunk = self.chunks[0].as_deref_mut().expect("promoted chunk 0");
                    return (slot_index, &mut chunk[offset]);
                }
            }
            return (slot_index, &mut self.first_small[offset]);
        }
        while let Some(index) = self.empty_chunks.pop() {
            if self.chunks.get(index).is_some_and(Option::is_none) {
                self.chunks[index] = Some(allocated_chunk());
                self.meta[index] = ChunkMeta {
                    cursor: 1,
                    occupied: 1,
                };
                self.active_chunk = Some(index);
                let slot_index = u32::try_from(index * SLAB_CHUNK_LEN).expect("slab slot overflow");
                let chunk = self.chunks[index].as_deref_mut().expect("reused chunk");
                return (slot_index, &mut chunk[0]);
            }
        }
        let index = self.chunks.len();
        self.chunks.push(Some(allocated_chunk()));
        self.meta.push(ChunkMeta {
            cursor: 1,
            occupied: 1,
        });
        self.active_chunk = Some(index);
        let slot_index = u32::try_from(index * SLAB_CHUNK_LEN).expect("slab slot overflow");
        let chunk = self.chunks[index].as_deref_mut().expect("pushed chunk");
        (slot_index, &mut chunk[0])
    }

    #[cold]
    #[inline(never)]
    fn grow_first_small(&mut self, target: usize) {
        let mut next = std::mem::take(&mut self.first_small).into_vec();
        next.reserve_exact(target.saturating_sub(next.len()));
        next.resize_with(target, || None);
        self.first_small = next.into_boxed_slice();
    }

    #[cold]
    #[inline(never)]
    fn promote_first_small(&mut self) {
        let mut chunk = allocated_chunk::<N>();
        for (dst, src) in chunk.iter_mut().zip(self.first_small.iter_mut()) {
            *dst = src.take();
        }
        self.first_small = Box::default();
        self.chunks.push(Some(chunk));
        self.active_chunk = Some(0);
    }

    #[inline]
    pub(crate) fn slot_ref(&self, index: u32) -> Option<&N> {
        let idx = index as usize;
        if let Some(chunk) = self.chunks.get(idx / SLAB_CHUNK_LEN) {
            return chunk.as_deref()?[idx % SLAB_CHUNK_LEN].as_ref();
        }
        self.first_small.get(idx)?.as_ref()
    }

    #[inline]
    pub(crate) fn slot_mut(&mut self, index: u32) -> Option<&mut N> {
        let idx = index as usize;
        if let Some(chunk) = self.chunks.get_mut(idx / SLAB_CHUNK_LEN) {
            return chunk.as_deref_mut()?[idx % SLAB_CHUNK_LEN].as_mut();
        }
        self.first_small.get_mut(idx)?.as_mut()
    }

    #[inline]
    pub(crate) fn take_slot_temporarily(&mut self, index: u32) -> Option<N> {
        let idx = index as usize;
        if let Some(chunk) = self.chunks.get_mut(idx / SLAB_CHUNK_LEN) {
            return chunk.as_deref_mut()?[idx % SLAB_CHUNK_LEN].take();
        }
        self.first_small.get_mut(idx)?.take()
    }

    #[inline]
    pub(crate) fn put_back_slot(&mut self, index: u32, node: N) {
        let idx = index as usize;
        let slot = if let Some(Some(chunk)) = self.chunks.get_mut(idx / SLAB_CHUNK_LEN) {
            &mut chunk[idx % SLAB_CHUNK_LEN]
        } else if let Some(slot) = self.first_small.get_mut(idx) {
            slot
        } else {
            return;
        };
        if slot.is_none() {
            *slot = Some(node);
        }
    }

    pub(crate) fn remove_slot(&mut self, index: u32) -> Option<N> {
        let idx = index as usize;
        let chunk_index = idx / SLAB_CHUNK_LEN;
        let offset = idx % SLAB_CHUNK_LEN;
        let node = if let Some(chunk) = self.chunks.get_mut(chunk_index) {
            chunk.as_deref_mut()?[offset].take()?
        } else {
            self.first_small.get_mut(idx)?.take()?
        };
        let meta = &mut self.meta[chunk_index];
        meta.occupied = meta.occupied.saturating_sub(1);
        if meta.occupied == 0 {
            self.release_empty_chunk(chunk_index);
        } else {
            self.free_slots.push(index);
        }
        Some(node)
    }

    #[cold]
    #[inline(never)]
    fn release_empty_chunk(&mut self, chunk_index: usize) {
        if self.chunks.is_empty() {
            self.first_small = Box::default();
            self.meta.clear();
            self.free_slots.clear();
            self.active_chunk = None;
            return;
        }
        self.chunks[chunk_index] = None;
        self.meta[chunk_index] = ChunkMeta::default();
        remove_chunk_free_slots(
            chunk_index,
            self.chunks.len(),
            &mut self.free_slots,
            &mut self.active_chunk,
            &mut self.empty_chunks,
        );
        if chunk_index + 1 == self.chunks.len() {
            while self.chunks.last().is_some_and(Option::is_none) {
                self.chunks.pop();
                self.meta.pop();
            }
            trim_slab_after_pop(
                self.chunks.len(),
                &mut self.free_slots,
                &mut self.active_chunk,
                &mut self.empty_chunks,
            );
        }
    }

    fn compact_into_fresh_chunks(
        &mut self,
        slab_id: u8,
        stable_index: &mut StableIndex,
        pools: &mut RecyclePools,
    ) {
        #[derive(Clone, Copy)]
        enum CompactionSlot {
            Live,
            Pooled,
        }
        let mut fresh = Self::default();
        let mut moved = |old_index: u32, kind: CompactionSlot| -> Option<u32> {
            let idx = old_index as usize;
            let mut node = if let Some(chunk) = self.chunks.get_mut(idx / SLAB_CHUNK_LEN) {
                chunk.as_deref_mut()?[idx % SLAB_CHUNK_LEN].take()?
            } else {
                self.first_small.get_mut(idx)?.take()?
            };
            if matches!(kind, CompactionSlot::Live) {
                node.shrink_for_live_compaction();
            }
            Some(fresh.alloc_with(|| node, |_| {}))
        };

        stable_index.for_each_live_slot_mut(|slot| {
            if slot.slab_id() == Some(slab_id)
                && let Some(new_index) = moved(slot.index(), CompactionSlot::Live)
            {
                *slot = DenseSlot::slab(slab_id, new_index);
            }
        });
        if let Some(pool) = pools.find_mut(&TypeId::of::<N>()) {
            pool.remap_slab_slots(slab_id, |old_index| {
                moved(old_index, CompactionSlot::Pooled)
            });
        }
        *self = fresh;
    }
}

// `Any` comes first, so a slab upcasts to `dyn Any` with no call.
pub(crate) trait ErasedNodeSlab: Any {
    fn node_ref(&self, index: u32) -> Option<&dyn Node>;
    // The parent of the node at `index`, in one call: a walk up the tree
    // reads it at every step.
    fn parent(&self, index: u32) -> Option<NodeId>;
    fn node_mut(&mut self, index: u32) -> Option<&mut dyn Node>;
    fn take_boxed(&mut self, index: u32) -> Option<Box<dyn Node>>;
    fn put_back_boxed(&mut self, index: u32, node: Box<dyn Node>);
    fn remove_and_drop(&mut self, index: u32);
    fn remove_into_boxed(&mut self, index: u32) -> Option<Box<dyn Node>>;
    fn slot_heap_bytes(&self, index: u32) -> usize;
    fn free_slot_count(&self) -> usize;
    fn empty_chunk_count(&self) -> usize;
    fn compact_chunks(
        &mut self,
        slab_id: u8,
        stable_index: &mut StableIndex,
        pools: &mut RecyclePools,
    );
}

impl<N: Node + 'static> ErasedNodeSlab for TypedSlab<N> {
    #[inline]
    fn node_ref(&self, index: u32) -> Option<&dyn Node> {
        self.slot_ref(index).map(|node| node as &dyn Node)
    }

    #[inline]
    fn parent(&self, index: u32) -> Option<NodeId> {
        self.slot_ref(index)?.parent()
    }

    #[inline]
    fn node_mut(&mut self, index: u32) -> Option<&mut dyn Node> {
        self.slot_mut(index).map(|node| node as &mut dyn Node)
    }

    fn take_boxed(&mut self, index: u32) -> Option<Box<dyn Node>> {
        self.take_slot_temporarily(index)
            .map(|node| Box::new(node) as Box<dyn Node>)
    }

    fn put_back_boxed(&mut self, index: u32, node: Box<dyn Node>) {
        if let Ok(typed) = (node as Box<dyn Any>).downcast::<N>() {
            self.put_back_slot(index, *typed);
        }
    }

    fn remove_and_drop(&mut self, index: u32) {
        drop(self.remove_slot(index));
    }

    fn remove_into_boxed(&mut self, index: u32) -> Option<Box<dyn Node>> {
        self.remove_slot(index)
            .map(|node| Box::new(node) as Box<dyn Node>)
    }

    fn slot_heap_bytes(&self, index: u32) -> usize {
        self.slot_ref(index)
            .map_or(0, |node| size_of::<N>() + node.debug_heap_bytes())
    }

    fn free_slot_count(&self) -> usize {
        self.free_slots.len()
    }

    fn empty_chunk_count(&self) -> usize {
        self.empty_chunks.len()
    }

    fn compact_chunks(
        &mut self,
        slab_id: u8,
        stable_index: &mut StableIndex,
        pools: &mut RecyclePools,
    ) {
        self.compact_into_fresh_chunks(slab_id, stable_index, pools);
    }
}

struct EmptySlab;

impl ErasedNodeSlab for EmptySlab {
    fn node_ref(&self, _index: u32) -> Option<&dyn Node> {
        None
    }

    fn parent(&self, _index: u32) -> Option<NodeId> {
        None
    }

    fn node_mut(&mut self, _index: u32) -> Option<&mut dyn Node> {
        None
    }

    fn take_boxed(&mut self, _index: u32) -> Option<Box<dyn Node>> {
        None
    }

    fn put_back_boxed(&mut self, _index: u32, _node: Box<dyn Node>) {}

    fn remove_and_drop(&mut self, _index: u32) {}

    fn remove_into_boxed(&mut self, _index: u32) -> Option<Box<dyn Node>> {
        None
    }

    fn slot_heap_bytes(&self, _index: u32) -> usize {
        0
    }

    fn free_slot_count(&self) -> usize {
        0
    }

    fn empty_chunk_count(&self) -> usize {
        0
    }

    fn compact_chunks(
        &mut self,
        _slab_id: u8,
        _stable_index: &mut StableIndex,
        _pools: &mut RecyclePools,
    ) {
    }
}

// Selects whether a newly created slab may claim the inline `slab_id = 0` slot.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SlabTier {
    Primary,
    Secondary,
}

pub(crate) struct NodeSlabs {
    primary: Box<dyn ErasedNodeSlab>,
    primary_type: Option<TypeId>,
    other_types: Vec<TypeId>,
    other_slabs: Vec<Box<dyn ErasedNodeSlab>>,
    boxed: Vec<Option<Box<dyn Node>>>,
    boxed_free: Vec<u32>,
}

impl Default for NodeSlabs {
    fn default() -> Self {
        Self {
            primary: Box::new(EmptySlab),
            primary_type: None,
            other_types: Vec::new(),
            other_slabs: Vec::new(),
            boxed: Vec::new(),
            boxed_free: Vec::new(),
        }
    }
}

impl NodeSlabs {
    #[inline]
    pub(crate) fn slab_id_for<N: Node + 'static>(&self) -> Option<u8> {
        let target = TypeId::of::<N>();
        if self.primary_type == Some(target) {
            return Some(0);
        }
        self.other_types
            .iter()
            .position(|&ty| ty == target)
            .map(|index| u8::try_from(index + 1).expect("slab count fits u8"))
    }

    #[inline]
    pub(crate) fn slab_mut_or_create<N: Node + 'static>(
        &mut self,
        tier: SlabTier,
    ) -> Option<(u8, &mut TypedSlab<N>)> {
        let id = match self.slab_id_for::<N>() {
            Some(id) => id,
            None => self.create_slab::<N>(tier)?,
        };
        let slab: &mut dyn Any = if id == 0 {
            &mut *self.primary
        } else {
            &mut *self.other_slabs[usize::from(id - 1)]
        };
        let slab = slab.downcast_mut::<TypedSlab<N>>().expect("matched TypeId");
        Some((id, slab))
    }

    #[cold]
    #[inline(never)]
    fn create_slab<N: Node + 'static>(&mut self, tier: SlabTier) -> Option<u8> {
        if tier == SlabTier::Primary && self.primary_type.is_none() {
            self.primary_type = Some(TypeId::of::<N>());
            self.primary = Box::new(TypedSlab::<N>::default());
            return Some(0);
        }
        let id = u8::try_from(self.other_slabs.len() + 1).ok()?;
        if id >= BOXED_SLAB {
            return None;
        }
        self.other_types.push(TypeId::of::<N>());
        self.other_slabs.push(Box::new(TypedSlab::<N>::default()));
        Some(id)
    }

    #[inline]
    pub(crate) fn primary_ref(&self) -> &dyn ErasedNodeSlab {
        &*self.primary
    }

    #[inline]
    pub(crate) fn primary_mut(&mut self) -> &mut dyn ErasedNodeSlab {
        &mut *self.primary
    }

    #[inline]
    pub(crate) fn primary_typed_mut<N: Node + 'static>(&mut self) -> Option<&mut TypedSlab<N>> {
        let slab: &mut dyn Any = &mut *self.primary;
        slab.downcast_mut::<TypedSlab<N>>()
    }

    #[inline]
    pub(crate) fn erased_ref(&self, slab_id: u8) -> Option<&dyn ErasedNodeSlab> {
        if slab_id == 0 {
            Some(&*self.primary)
        } else {
            self.other_slabs
                .get(usize::from(slab_id - 1))
                .map(Box::as_ref)
        }
    }

    #[inline]
    pub(crate) fn erased_mut(&mut self, slab_id: u8) -> Option<&mut dyn ErasedNodeSlab> {
        if slab_id == 0 {
            Some(&mut *self.primary)
        } else {
            self.other_slabs
                .get_mut(usize::from(slab_id - 1))
                .map(Box::as_mut)
        }
    }

    #[inline]
    pub(crate) fn has_slab(&self, slab_id: u8) -> bool {
        slab_id == 0 || usize::from(slab_id - 1) < self.other_slabs.len()
    }

    #[inline]
    pub(crate) fn erased_any_ref(&self, slab_id: u8) -> Option<&dyn Any> {
        if slab_id == 0 {
            Some(&*self.primary)
        } else {
            self.other_slabs
                .get(usize::from(slab_id - 1))
                .map(|slab| &**slab as &dyn Any)
        }
    }

    #[inline]
    pub(crate) fn erased_any_mut(&mut self, slab_id: u8) -> Option<&mut dyn Any> {
        if slab_id == 0 {
            Some(&mut *self.primary)
        } else {
            self.other_slabs
                .get_mut(usize::from(slab_id - 1))
                .map(|slab| &mut **slab as &mut dyn Any)
        }
    }

    #[inline]
    pub(crate) fn slab_ref<N: Node + 'static>(&self, slab_id: u8) -> Option<&TypedSlab<N>> {
        self.erased_any_ref(slab_id)?.downcast_ref::<TypedSlab<N>>()
    }

    #[inline]
    pub(crate) fn slab_mut<N: Node + 'static>(&mut self, slab_id: u8) -> Option<&mut TypedSlab<N>> {
        self.erased_any_mut(slab_id)?.downcast_mut::<TypedSlab<N>>()
    }

    pub(crate) fn insert_boxed(&mut self, node: Box<dyn Node>) -> DenseSlot {
        if let Some(index) = self.boxed_free.pop() {
            debug_assert!(
                self.boxed[index as usize].is_none(),
                "free boxed slot must be empty"
            );
            self.boxed[index as usize] = Some(node);
            return DenseSlot::boxed(index);
        }
        let index = u32::try_from(self.boxed.len()).expect("boxed slot overflow");
        self.boxed.push(Some(node));
        DenseSlot::boxed(index)
    }

    #[inline]
    pub(crate) fn node_ref(&self, slot: DenseSlot) -> Option<&dyn Node> {
        if let Some(slab) = self.erased_ref(slot.slab_byte()) {
            return slab.node_ref(slot.index());
        }
        self.boxed_node_ref(slot)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn boxed_node_ref(&self, slot: DenseSlot) -> Option<&dyn Node> {
        if !slot.is_boxed() {
            return None;
        }
        self.boxed.get(slot.index() as usize)?.as_deref()
    }

    #[inline]
    pub(crate) fn parent(&self, slot: DenseSlot) -> Option<NodeId> {
        if let Some(slab) = self.erased_ref(slot.slab_byte()) {
            return slab.parent(slot.index());
        }
        self.boxed_parent(slot)
    }

    #[cold]
    #[inline(never)]
    fn boxed_parent(&self, slot: DenseSlot) -> Option<NodeId> {
        self.boxed_node_ref(slot)?.parent()
    }

    #[inline]
    pub(crate) fn node_mut(&mut self, slot: DenseSlot) -> Option<&mut dyn Node> {
        let slab_byte = slot.slab_byte();
        if slab_byte == 0 {
            return self.primary.node_mut(slot.index());
        }
        let other_index = usize::from(slab_byte - 1);
        if other_index < self.other_slabs.len() {
            return self.other_slabs[other_index].node_mut(slot.index());
        }
        self.boxed_node_mut(slot)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn boxed_node_mut(&mut self, slot: DenseSlot) -> Option<&mut dyn Node> {
        if !slot.is_boxed() {
            return None;
        }
        self.boxed.get_mut(slot.index() as usize)?.as_deref_mut()
    }

    #[inline]
    pub(crate) fn typed_ref<N: Node + 'static>(&self, slot: DenseSlot) -> Option<&N> {
        if let Some(slab) = self.slab_ref::<N>(slot.slab_byte()) {
            return slab.slot_ref(slot.index());
        }
        self.boxed_typed_ref(slot)
    }

    #[inline]
    pub(crate) fn typed_mut<N: Node + 'static>(&mut self, slot: DenseSlot) -> Option<&mut N> {
        let slab_byte = slot.slab_byte();
        if slab_byte == 0 {
            return self.primary_typed_mut::<N>()?.slot_mut(slot.index());
        }
        let other_index = usize::from(slab_byte - 1);
        if other_index < self.other_slabs.len() {
            let slab: &mut dyn Any = &mut *self.other_slabs[other_index];
            return slab.downcast_mut::<TypedSlab<N>>()?.slot_mut(slot.index());
        }
        self.boxed_typed_mut(slot)
    }

    // `typed_ref` of an empty, lent or boxed slot, out of line: emitted nodes
    // live in typed slabs.
    #[cold]
    #[inline(never)]
    pub(crate) fn boxed_typed_ref<N: Node + 'static>(&self, slot: DenseSlot) -> Option<&N> {
        if !slot.is_boxed() {
            return None;
        }
        let node: &dyn Any = self.boxed.get(slot.index() as usize)?.as_deref()?;
        node.downcast_ref::<N>()
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn boxed_typed_mut<N: Node + 'static>(&mut self, slot: DenseSlot) -> Option<&mut N> {
        if !slot.is_boxed() {
            return None;
        }
        let node: &mut dyn Any = self.boxed.get_mut(slot.index() as usize)?.as_deref_mut()?;
        node.downcast_mut::<N>()
    }

    pub(crate) fn take_boxed_temporarily(&mut self, slot: DenseSlot) -> Option<Box<dyn Node>> {
        if !slot.is_live() {
            return None;
        }
        if slot.is_boxed() {
            return self.boxed.get_mut(slot.index() as usize)?.take();
        }
        self.erased_mut(slot.slab_byte())?.take_boxed(slot.index())
    }

    pub(crate) fn put_back_boxed(&mut self, slot: DenseSlot, node: Box<dyn Node>) {
        if !slot.is_live() {
            return;
        }
        if slot.is_boxed() {
            if let Some(held @ None) = self.boxed.get_mut(slot.index() as usize) {
                *held = Some(node);
            }
            return;
        }
        if let Some(slab) = self.erased_mut(slot.slab_byte()) {
            slab.put_back_boxed(slot.index(), node);
        }
    }

    pub(crate) fn remove_into_pooled_shell(&mut self, slot: DenseSlot) -> Option<PooledShell> {
        if !slot.is_live() {
            return None;
        }
        if slot.is_boxed() {
            let node = self.boxed.get_mut(slot.index() as usize)?.take()?;
            self.boxed_free.push(slot.index());
            return Some(PooledShell::Boxed(node));
        }
        Some(PooledShell::Slab {
            slab: slot.slab_byte(),
            index: slot.index(),
        })
    }

    pub(crate) fn free_slot(&mut self, slot: DenseSlot) {
        if !slot.is_live() {
            return;
        }
        if slot.is_boxed() {
            if let Some(held) = self.boxed.get_mut(slot.index() as usize)
                && held.take().is_some()
            {
                self.boxed_free.push(slot.index());
            }
            return;
        }
        if let Some(slab) = self.erased_mut(slot.slab_byte()) {
            slab.remove_and_drop(slot.index());
        }
    }

    pub(crate) fn free_pooled_shell(&mut self, shell: PooledShell) {
        match shell {
            PooledShell::Boxed(node) => drop(node),
            PooledShell::Slab { slab, index } => self.free_slot(DenseSlot::slab(slab, index)),
        }
    }

    pub(crate) fn pooled_shell_into_boxed(&mut self, shell: PooledShell) -> Option<Box<dyn Node>> {
        match shell {
            PooledShell::Boxed(node) => Some(node),
            PooledShell::Slab { slab, index } => self.erased_mut(slab)?.remove_into_boxed(index),
        }
    }

    pub(crate) fn slot_heap_bytes(&self, slot: DenseSlot) -> usize {
        if !slot.is_live() {
            return 0;
        }
        if slot.is_boxed() {
            return self
                .boxed
                .get(slot.index() as usize)
                .and_then(Option::as_deref)
                .map_or(0, |node| size_of_val(node) + node.debug_heap_bytes());
        }
        self.erased_ref(slot.slab_byte())
            .map_or(0, |slab| slab.slot_heap_bytes(slot.index()))
    }

    pub(crate) fn pooled_shell_heap_bytes(&self, shell: &PooledShell) -> usize {
        match shell {
            PooledShell::Boxed(node) => size_of_val(&**node) + node.debug_heap_bytes(),
            PooledShell::Slab { slab, index } => {
                self.slot_heap_bytes(DenseSlot::slab(*slab, *index))
            }
        }
    }

    pub(crate) fn free_slot_count(&self) -> usize {
        self.boxed_free.len()
            + self.primary.free_slot_count()
            + self
                .other_slabs
                .iter()
                .map(|slab| slab.free_slot_count())
                .sum::<usize>()
    }

    pub(crate) fn empty_chunk_count(&self) -> usize {
        self.primary.empty_chunk_count()
            + self
                .other_slabs
                .iter()
                .map(|slab| slab.empty_chunk_count())
                .sum::<usize>()
    }

    pub(crate) fn compact_all_slabs(
        &mut self,
        stable_index: &mut StableIndex,
        pools: &mut RecyclePools,
    ) {
        let mut new_boxed = Vec::new();
        stable_index.for_each_live_slot_mut(|slot| {
            if slot.is_boxed()
                && let Some(mut node) = self
                    .boxed
                    .get_mut(slot.index() as usize)
                    .and_then(Option::take)
            {
                if let Some(rehoused) = node.rehouse_for_live_compaction() {
                    node = rehoused;
                }
                let new_index = u32::try_from(new_boxed.len()).expect("boxed slot overflow");
                new_boxed.push(Some(node));
                *slot = DenseSlot::boxed(new_index);
            }
        });
        self.boxed = new_boxed;
        self.boxed_free.clear();

        if self.primary_type.is_some() {
            self.primary.compact_chunks(0, stable_index, pools);
        }
        for (index, slab) in self.other_slabs.iter_mut().enumerate() {
            let slab_id = u8::try_from(index + 1).expect("slab count fits u8");
            slab.compact_chunks(slab_id, stable_index, pools);
        }
    }
}
