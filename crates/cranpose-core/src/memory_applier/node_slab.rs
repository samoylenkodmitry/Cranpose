use std::{
    any::{Any, TypeId},
    mem::size_of,
};

use crate::{Node, NodeId, RecycleOrigin, RecyclePools};

#[cfg(target_pointer_width = "32")]
const SLAB_CHUNK_LEN: usize = 64;
#[cfg(not(target_pointer_width = "32"))]
const SLAB_CHUNK_LEN: usize = 256;
const FIRST_CHUNK_CAP: usize = 8;
const EMPTY_SLAB: u16 = u16::MAX;
const BOXED_SLAB: u16 = u16::MAX - 1;

// One entry of `MemoryApplier`'s dense slot table: empty, a boxed `dyn Node`,
// or an index into a concrete `TypedSlab<N>`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct DenseSlot {
    slab: u16,
    origin: RecycleOrigin,
    index: u32,
}

const _: () = assert!(size_of::<DenseSlot>() == 8, "DenseSlot stays 8 B");

impl Default for DenseSlot {
    #[inline]
    fn default() -> Self {
        Self::EMPTY
    }
}

impl DenseSlot {
    pub(crate) const EMPTY: Self = Self {
        slab: EMPTY_SLAB,
        origin: RecycleOrigin::Cold,
        index: 0,
    };

    #[inline]
    pub(crate) const fn boxed(index: u32) -> Self {
        Self {
            slab: BOXED_SLAB,
            origin: RecycleOrigin::Cold,
            index,
        }
    }

    #[inline]
    pub(crate) const fn slab(slab: u16, index: u32) -> Self {
        Self {
            slab,
            origin: RecycleOrigin::Cold,
            index,
        }
    }

    #[inline]
    pub(crate) const fn origin(self) -> RecycleOrigin {
        self.origin
    }

    #[inline]
    pub(crate) const fn with_origin(mut self, origin: RecycleOrigin) -> Self {
        self.origin = origin;
        self
    }

    #[inline]
    pub(crate) fn set_origin(&mut self, origin: RecycleOrigin) {
        self.origin = origin;
    }

    #[inline]
    pub(crate) const fn is_empty(self) -> bool {
        self.slab == EMPTY_SLAB
    }

    #[inline]
    pub(crate) const fn is_live(self) -> bool {
        self.slab != EMPTY_SLAB
    }

    #[inline]
    pub(crate) const fn is_boxed(self) -> bool {
        self.slab == BOXED_SLAB
    }

    #[inline]
    pub(crate) const fn slab_id(self) -> Option<u16> {
        if self.slab < BOXED_SLAB {
            Some(self.slab)
        } else {
            None
        }
    }

    #[inline]
    pub(crate) const fn index(self) -> u32 {
        self.index
    }
}

// A recycled node shell held in a `RecyclePool`: either a heap-boxed node or
// an in-place slot inside a concrete `TypedSlab<N>`.
pub(crate) enum PooledShell {
    Boxed(Box<dyn Node>),
    Slab { slab: u16, index: u32 },
}

struct SlabChunk<N> {
    slots: Vec<Option<N>>,
    cursor: u16,
    occupied: u16,
}

impl<N> SlabChunk<N> {
    fn allocated(chunk_index: usize) -> Self {
        let cap = if chunk_index == 0 {
            FIRST_CHUNK_CAP
        } else {
            SLAB_CHUNK_LEN
        };
        let mut slots = Vec::with_capacity(cap);
        slots.resize_with(cap, || None);
        Self {
            slots,
            cursor: 0,
            occupied: 0,
        }
    }

    #[inline]
    fn has_room(&self) -> bool {
        !self.slots.is_empty() && usize::from(self.cursor) < SLAB_CHUNK_LEN
    }

    #[cold]
    #[inline(never)]
    fn grow_first_chunk(&mut self) {
        let target = (self.slots.len() * 4).clamp(FIRST_CHUNK_CAP, SLAB_CHUNK_LEN);
        self.slots.reserve_exact(target - self.slots.len());
        self.slots.resize_with(target, || None);
    }
}

pub(crate) struct TypedSlab<N: Node + 'static> {
    chunks: Vec<SlabChunk<N>>,
    free_slots: Vec<u32>,
    empty_chunks: Vec<usize>,
    active_chunk: Option<usize>,
}

impl<N: Node + 'static> Default for TypedSlab<N> {
    fn default() -> Self {
        Self {
            chunks: Vec::new(),
            free_slots: Vec::new(),
            empty_chunks: Vec::new(),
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
            let chunk_index = index as usize / SLAB_CHUNK_LEN;
            let offset = index as usize % SLAB_CHUNK_LEN;
            let chunk = &mut self.chunks[chunk_index];
            chunk.occupied += 1;
            let node = write_empty_slot(&mut chunk.slots[offset], init);
            after(node);
            return index;
        }

        let chunk_index = self.active_chunk_index();
        let chunk = &mut self.chunks[chunk_index];
        let offset = usize::from(chunk.cursor);
        if offset == chunk.slots.len() {
            chunk.grow_first_chunk();
        }
        chunk.cursor += 1;
        chunk.occupied += 1;
        let node = write_empty_slot(&mut chunk.slots[offset], init);
        after(node);
        u32::try_from(chunk_index * SLAB_CHUNK_LEN + offset).expect("slab slot overflow")
    }

    fn active_chunk_index(&mut self) -> usize {
        if let Some(index) = self.active_chunk
            && self.chunks[index].has_room()
        {
            return index;
        }
        if let Some(index) = self.empty_chunks.pop() {
            self.chunks[index] = SlabChunk::allocated(index);
            self.active_chunk = Some(index);
            return index;
        }
        let index = self.chunks.len();
        self.chunks.push(SlabChunk::allocated(index));
        self.active_chunk = Some(index);
        index
    }

    #[inline]
    pub(crate) fn slot_ref(&self, index: u32) -> Option<&N> {
        let chunk = self.chunks.get(index as usize / SLAB_CHUNK_LEN)?;
        chunk.slots.get(index as usize % SLAB_CHUNK_LEN)?.as_ref()
    }

    #[inline]
    pub(crate) fn slot_mut(&mut self, index: u32) -> Option<&mut N> {
        let chunk = self.chunks.get_mut(index as usize / SLAB_CHUNK_LEN)?;
        chunk
            .slots
            .get_mut(index as usize % SLAB_CHUNK_LEN)?
            .as_mut()
    }

    #[inline]
    pub(crate) fn take_slot_temporarily(&mut self, index: u32) -> Option<N> {
        let chunk = self.chunks.get_mut(index as usize / SLAB_CHUNK_LEN)?;
        chunk.slots.get_mut(index as usize % SLAB_CHUNK_LEN)?.take()
    }

    #[inline]
    pub(crate) fn put_back_slot(&mut self, index: u32, node: N) {
        if let Some(chunk) = self.chunks.get_mut(index as usize / SLAB_CHUNK_LEN)
            && let Some(slot @ None) = chunk.slots.get_mut(index as usize % SLAB_CHUNK_LEN)
        {
            *slot = Some(node);
        }
    }

    pub(crate) fn remove_slot(&mut self, index: u32) -> Option<N> {
        let chunk_index = index as usize / SLAB_CHUNK_LEN;
        let offset = index as usize % SLAB_CHUNK_LEN;
        let chunk = self.chunks.get_mut(chunk_index)?;
        let node = chunk.slots.get_mut(offset)?.take()?;
        chunk.occupied = chunk.occupied.saturating_sub(1);
        if chunk.occupied == 0 {
            chunk.slots = Vec::new();
            chunk.cursor = 0;
            if self.active_chunk == Some(chunk_index) {
                self.active_chunk = None;
            }
            self.empty_chunks.push(chunk_index);
            let chunk_len = u32::try_from(SLAB_CHUNK_LEN).expect("slab chunk length fits u32");
            let start = u32::try_from(chunk_index).expect("slab chunk index fits u32") * chunk_len;
            let end = start + chunk_len;
            self.free_slots.retain(|&slot| slot < start || slot >= end);
        } else {
            self.free_slots.push(index);
        }
        Some(node)
    }

    fn compact_into_fresh_chunks(
        &mut self,
        slab_id: u16,
        live_slots: &mut [DenseSlot],
        pools: &mut RecyclePools,
    ) {
        #[derive(Clone, Copy)]
        enum CompactionSlot {
            Live,
            Pooled,
        }
        let mut fresh = Self::default();
        let mut moved = |old_index: u32, kind: CompactionSlot| -> Option<u32> {
            let chunk_index = old_index as usize / SLAB_CHUNK_LEN;
            let offset = old_index as usize % SLAB_CHUNK_LEN;
            let mut node = self
                .chunks
                .get_mut(chunk_index)?
                .slots
                .get_mut(offset)?
                .take()?;
            if matches!(kind, CompactionSlot::Live) {
                node.shrink_for_live_compaction();
            }
            Some(fresh.alloc_with(|| node, |_| {}))
        };

        for slot in live_slots {
            if slot.slab_id() == Some(slab_id)
                && let Some(new_index) = moved(slot.index(), CompactionSlot::Live)
            {
                *slot = DenseSlot::slab(slab_id, new_index).with_origin(slot.origin());
            }
        }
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
    fn compact_chunks(
        &mut self,
        slab_id: u16,
        live_slots: &mut [DenseSlot],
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

    fn compact_chunks(
        &mut self,
        slab_id: u16,
        live_slots: &mut [DenseSlot],
        pools: &mut RecyclePools,
    ) {
        self.compact_into_fresh_chunks(slab_id, live_slots, pools);
    }
}

#[derive(Default)]
pub(crate) struct NodeSlabs {
    slab_types: Vec<TypeId>,
    slabs: Vec<Box<dyn ErasedNodeSlab>>,
    boxed: Vec<Option<Box<dyn Node>>>,
    boxed_free: Vec<u32>,
}

impl NodeSlabs {
    #[inline]
    pub(crate) fn slab_id_for<N: Node + 'static>(&self) -> Option<u16> {
        let target = TypeId::of::<N>();
        self.slab_types
            .iter()
            .position(|&ty| ty == target)
            .map(|index| u16::try_from(index).expect("slab count overflow"))
    }

    #[inline]
    pub(crate) fn slab_mut_or_create<N: Node + 'static>(&mut self) -> (u16, &mut TypedSlab<N>) {
        let id = match self.slab_id_for::<N>() {
            Some(id) => id,
            None => self.create_slab::<N>(),
        };
        let slab: &mut dyn Any = &mut *self.slabs[usize::from(id)];
        let slab = slab.downcast_mut::<TypedSlab<N>>().expect("matched TypeId");
        (id, slab)
    }

    #[cold]
    #[inline(never)]
    fn create_slab<N: Node + 'static>(&mut self) -> u16 {
        let id = u16::try_from(self.slabs.len()).expect("slab count overflow");
        assert!(id < BOXED_SLAB, "too many distinct node types in applier");
        self.slab_types.push(TypeId::of::<N>());
        self.slabs.push(Box::new(TypedSlab::<N>::default()));
        id
    }

    #[inline]
    pub(crate) fn slab_ref<N: Node + 'static>(&self, slab_id: u16) -> Option<&TypedSlab<N>> {
        let slab: &dyn Any = &**self.slabs.get(usize::from(slab_id))?;
        slab.downcast_ref::<TypedSlab<N>>()
    }

    #[inline]
    pub(crate) fn slab_mut<N: Node + 'static>(
        &mut self,
        slab_id: u16,
    ) -> Option<&mut TypedSlab<N>> {
        let slab: &mut dyn Any = &mut **self.slabs.get_mut(usize::from(slab_id))?;
        slab.downcast_mut::<TypedSlab<N>>()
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
        if slot.is_empty() {
            return None;
        }
        if slot.is_boxed() {
            return self.boxed.get(slot.index() as usize)?.as_deref();
        }
        self.slabs.get(usize::from(slot.slab))?.node_ref(slot.index)
    }

    #[inline]
    pub(crate) fn parent(&self, slot: DenseSlot) -> Option<NodeId> {
        if slot.is_empty() {
            return None;
        }
        if slot.is_boxed() {
            return self.boxed.get(slot.index() as usize)?.as_deref()?.parent();
        }
        self.slabs.get(usize::from(slot.slab))?.parent(slot.index)
    }

    #[inline]
    pub(crate) fn node_mut(&mut self, slot: DenseSlot) -> Option<&mut dyn Node> {
        if slot.is_empty() {
            return None;
        }
        if slot.is_boxed() {
            return self.boxed.get_mut(slot.index() as usize)?.as_deref_mut();
        }
        self.slabs
            .get_mut(usize::from(slot.slab))?
            .node_mut(slot.index)
    }

    // Whether `slot` holds a node of the type `ty`: a slab answers by its
    // type, with no call.
    #[inline]
    pub(crate) fn holds_type(&self, slot: DenseSlot, ty: TypeId) -> bool {
        match slot.slab_id() {
            Some(slab_id) => self.slab_types.get(usize::from(slab_id)) == Some(&ty),
            None => {
                slot.is_boxed()
                    && self
                        .boxed
                        .get(slot.index() as usize)
                        .and_then(Option::as_deref)
                        .is_some_and(|node| {
                            let node: &dyn Any = node;
                            node.type_id() == ty
                        })
            }
        }
    }

    #[inline]
    pub(crate) fn typed_ref<N: Node + 'static>(&self, slot: DenseSlot) -> Option<&N> {
        match slot.slab_id() {
            Some(slab_id) => self.slab_ref::<N>(slab_id)?.slot_ref(slot.index),
            None => self.boxed_typed_ref(slot),
        }
    }

    #[inline]
    pub(crate) fn typed_mut<N: Node + 'static>(&mut self, slot: DenseSlot) -> Option<&mut N> {
        match slot.slab_id() {
            Some(slab_id) => self.slab_mut::<N>(slab_id)?.slot_mut(slot.index),
            None => self.boxed_typed_mut(slot),
        }
    }

    // `typed_ref` of an empty or a boxed slot, out of line: emitted nodes
    // live in typed slabs.
    #[cold]
    #[inline(never)]
    fn boxed_typed_ref<N: Node + 'static>(&self, slot: DenseSlot) -> Option<&N> {
        if !slot.is_boxed() {
            return None;
        }
        let node: &dyn Any = self.boxed.get(slot.index() as usize)?.as_deref()?;
        node.downcast_ref::<N>()
    }

    #[cold]
    #[inline(never)]
    fn boxed_typed_mut<N: Node + 'static>(&mut self, slot: DenseSlot) -> Option<&mut N> {
        if !slot.is_boxed() {
            return None;
        }
        let node: &mut dyn Any = self.boxed.get_mut(slot.index() as usize)?.as_deref_mut()?;
        node.downcast_mut::<N>()
    }

    pub(crate) fn take_boxed_temporarily(&mut self, slot: DenseSlot) -> Option<Box<dyn Node>> {
        if slot.is_empty() {
            return None;
        }
        if slot.is_boxed() {
            return self.boxed.get_mut(slot.index() as usize)?.take();
        }
        self.slabs
            .get_mut(usize::from(slot.slab))?
            .take_boxed(slot.index)
    }

    pub(crate) fn put_back_boxed(&mut self, slot: DenseSlot, node: Box<dyn Node>) {
        if slot.is_empty() {
            return;
        }
        if slot.is_boxed() {
            if let Some(held @ None) = self.boxed.get_mut(slot.index() as usize) {
                *held = Some(node);
            }
            return;
        }
        if let Some(slab) = self.slabs.get_mut(usize::from(slot.slab)) {
            slab.put_back_boxed(slot.index, node);
        }
    }

    pub(crate) fn remove_into_pooled_shell(&mut self, slot: DenseSlot) -> Option<PooledShell> {
        if slot.is_empty() {
            return None;
        }
        if slot.is_boxed() {
            let node = self.boxed.get_mut(slot.index() as usize)?.take()?;
            self.boxed_free.push(slot.index);
            return Some(PooledShell::Boxed(node));
        }
        Some(PooledShell::Slab {
            slab: slot.slab,
            index: slot.index,
        })
    }

    pub(crate) fn free_slot(&mut self, slot: DenseSlot) {
        if slot.is_empty() {
            return;
        }
        if slot.is_boxed() {
            if let Some(held) = self.boxed.get_mut(slot.index() as usize)
                && held.take().is_some()
            {
                self.boxed_free.push(slot.index);
            }
            return;
        }
        if let Some(slab) = self.slabs.get_mut(usize::from(slot.slab)) {
            slab.remove_and_drop(slot.index);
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
            PooledShell::Slab { slab, index } => self
                .slabs
                .get_mut(usize::from(slab))?
                .remove_into_boxed(index),
        }
    }

    pub(crate) fn slot_heap_bytes(&self, slot: DenseSlot) -> usize {
        if slot.is_empty() {
            return 0;
        }
        if slot.is_boxed() {
            return self
                .boxed
                .get(slot.index() as usize)
                .and_then(Option::as_deref)
                .map_or(0, |node| size_of_val(node) + node.debug_heap_bytes());
        }
        self.slabs
            .get(usize::from(slot.slab))
            .map_or(0, |slab| slab.slot_heap_bytes(slot.index))
    }

    pub(crate) fn pooled_shell_heap_bytes(&self, shell: &PooledShell) -> usize {
        match shell {
            PooledShell::Boxed(node) => size_of_val(&**node) + node.debug_heap_bytes(),
            PooledShell::Slab { slab, index } => {
                self.slot_heap_bytes(DenseSlot::slab(*slab, *index))
            }
        }
    }

    pub(crate) fn compact_all_slabs(
        &mut self,
        live_slots: &mut [DenseSlot],
        pools: &mut RecyclePools,
    ) {
        // Compact boxed entries to drop sparse capacity.
        let mut new_boxed = Vec::new();
        for slot in live_slots.iter_mut() {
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
                *slot = DenseSlot::boxed(new_index).with_origin(slot.origin());
            }
        }
        self.boxed = new_boxed;
        self.boxed_free.clear();

        // Compact each typed slab into fresh tightly-packed chunks.
        for (slab_index, slab) in self.slabs.iter_mut().enumerate() {
            let slab_id = u16::try_from(slab_index).expect("slab count overflow");
            slab.compact_chunks(slab_id, live_slots, pools);
        }
    }
}
