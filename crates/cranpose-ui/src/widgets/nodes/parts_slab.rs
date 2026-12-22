//! Thread-local chunked storage for `LayoutParts` slots.
//!
//! Chunks ascend in size (`4, 4, 8, 16, 32, 64, 128, 256` on 64-bit; capped
//! at `64` on 32-bit and `8` on `espidf`) so small screens pay no oversized
//! initial block while large screens batch 256 slots per `Rc<[PartsSlot]>`.
//!
//! Safety under reentrant layout and disposal follows "no physical reuse
//! during a layout read":
//! - Every live slot carries an odd generation (`1, 3, 5, ...`).
//! - Dropping an `OwnedParts` or recycling a `LayoutNode` calls the shared
//!   `retire()` path, which immediately advances the slot's generation to
//!   even so all existing `PartsHandle`s stop matching at once.
//! - While any `LayoutReadGuard` is active (`layout_read_depth > 0`),
//!   retired slots keep their contents and child spans intact and are never
//!   reused; refills allocate fresh slots.
//! - On outermost `LayoutReadGuard` exit (or immediately when depth is 0),
//!   retired slots are drained in a loop (capturing reentrant retirements),
//!   dropping callback-bearing policies and parent data outside all slab and
//!   map borrows before publishing freed indices.
//! - A slab-level generation watermark survives chunk destruction and spare
//!   recycling so an `(index, generation)` pair is never reissued.

use std::{cell::Cell, marker::PhantomData, rc::Rc};

use smallvec::SmallVec;

use super::{
    LayoutParts,
    child_span_pool::{ChildSpan, ChildSpanPool, decode_entry},
    parts_handle::{
        ChunkFreeBits, PARTS_CHUNK_MAX_LEN, PARTS_FIRST_CHUNK_LEN, PARTS_KEEP_SPARE_CHUNK,
        PartsHandle, PartsIndex, next_live_gen, next_retired_gen,
    },
};
use crate::{
    layout::LayoutRuntimeState,
    thread_state::{self, UiThreadState},
    widgets::held_policy::StoredMeasurePolicy,
};

const FIRST_CHUNK_LEN: usize = PARTS_FIRST_CHUNK_LEN;
const FIRST_SHIFT: u32 = FIRST_CHUNK_LEN.trailing_zeros();
const MAX_CHUNK_LEN: usize = PARTS_CHUNK_MAX_LEN;
const KEEP_SPARE_CHUNK: bool = PARTS_KEEP_SPARE_CHUNK;

const MAX_SHIFT: u32 = MAX_CHUNK_LEN.trailing_zeros();
const GROWTH_CHUNKS: usize = (MAX_SHIFT - FIRST_SHIFT + 1) as usize;

#[inline]
fn split_index(index: u32) -> (usize, usize) {
    (
        (index >> MAX_SHIFT) as usize,
        (index as usize) & (MAX_CHUNK_LEN - 1),
    )
}

#[inline]
fn chunk_len(chunk_id: usize) -> usize {
    if FIRST_CHUNK_LEN == MAX_CHUNK_LEN {
        return MAX_CHUNK_LEN;
    }
    if chunk_id == 0 {
        FIRST_CHUNK_LEN
    } else if chunk_id < GROWTH_CHUNKS {
        FIRST_CHUNK_LEN << (chunk_id - 1)
    } else {
        MAX_CHUNK_LEN
    }
}

#[inline]
fn chunk_start(chunk_id: usize) -> u32 {
    u32::try_from(chunk_id << MAX_SHIFT).expect("PartsSlab slot index fits in u32")
}

// Unique owner of one `PartsSlot`, held by `LayoutNode` and
// `SubcomposeLayoutNode`. `EMPTY` is held by bare/recycled shells at zero
// allocation and zero TLS cost.
pub(crate) struct OwnedParts {
    handle: Option<PartsHandle>,
}

const _: () = assert!(
    size_of::<OwnedParts>() == size_of::<PartsHandle>(),
    "OwnedParts stays handle-sized"
);

impl OwnedParts {
    pub(crate) const EMPTY: Self = Self { handle: None };

    #[inline]
    pub(crate) fn new(policy: StoredMeasurePolicy) -> Self {
        let should_drain = thread_state::cells(|cells| {
            cells.has_pending_parts_reclaim.get() && cells.layout_read_depth.get() == 0
        });
        let handle = thread_state::with_state(|state| {
            if should_drain {
                drain_pending_in_state(state);
            }
            state.parts_slab.borrow_mut().allocate(policy)
        });
        Self {
            handle: Some(handle),
        }
    }

    #[inline]
    pub(crate) fn empty_policy() -> Self {
        Self::new(StoredMeasurePolicy::empty())
    }

    #[inline]
    pub(crate) fn handle(&self) -> PartsHandle {
        self.handle.expect("live node owns a PartsSlot")
    }

    #[inline]
    pub(crate) fn parts_ref(&self) -> PartsRef {
        let handle = self.handle();
        thread_state::with_state(|state| state.parts_slab.borrow().owned_ref(handle))
    }

    #[inline]
    pub(crate) fn with<R>(&self, f: impl FnOnce(&LayoutParts, PartsIndex) -> R) -> R {
        let handle = self.handle();
        thread_state::with_state(|state| {
            let slab = state.parts_slab.borrow();
            let slot = slab.owned_slot(handle);
            f(&slot.parts, handle.index())
        })
    }

    #[inline]
    pub(crate) fn with_live_slot<R>(&self, f: impl FnOnce(LivePartsSlot<'_>) -> R) -> R {
        let handle = self.handle();
        thread_state::with_state(|state| {
            let slab = state.parts_slab.borrow();
            let chunk = slab.owned_chunk(handle);
            f(LivePartsSlot { chunk, handle })
        })
    }

    #[cfg_attr(target_os = "espidf", inline(never))]
    #[cfg_attr(not(target_os = "espidf"), inline)]
    pub(crate) fn mark_descendant_needs_layout(&self, measure: bool) {
        self.with(|parts, _| parts.cache().mark_descendant_needs_layout(measure));
    }

    #[cfg_attr(target_os = "espidf", inline(never))]
    #[cfg_attr(not(target_os = "espidf"), inline)]
    pub(crate) fn descendant_needs_layout(&self) -> bool {
        self.with(|parts, _| parts.cache().dirt().descendant.layout)
    }

    #[cfg_attr(target_os = "espidf", inline(never))]
    #[cfg_attr(not(target_os = "espidf"), inline)]
    pub(crate) fn descendant_needs_measure(&self) -> bool {
        self.with(|parts, _| parts.cache().dirt().descendant.measure)
    }

    #[cfg_attr(target_os = "espidf", inline(never))]
    #[cfg_attr(not(target_os = "espidf"), inline)]
    pub(crate) fn layout_dirty(&self) -> bool {
        self.with(|parts, _| {
            let dirt = parts.cache().dirt();
            dirt.layout || dirt.measure || dirt.descendant.layout || dirt.descendant.measure
        })
    }

    // Retires the owned slot through the shared Drop/recycle path.
    #[inline]
    pub(crate) fn retire(&mut self) {
        if let Some(handle) = self.handle.take() {
            retire_handle(handle);
        }
    }

    // Releases this node's child-measurement record from its previous parent
    // when reparented or detached, advancing the old parent's cache revision
    // so any active kept-measurement walk refuses the keep.
    pub(crate) fn detach_from_parent_record(&self) {
        let Some(handle) = self.handle else {
            return;
        };
        let dropped_parent_data = thread_state::with(|state| {
            let slab = state.parts_slab.borrow();
            let slot = slab.live_slot(handle)?;
            let record = slot.parts.record();
            if !record.is_bound() {
                return None;
            }
            let old_parent = record.parent();
            let dropped = record.release_taking_parent_data_in(handle.index(), state, &slab);
            if let Some(parent_handle) = old_parent
                && let Some(parent_slot) = slab.live_slot(parent_handle)
            {
                parent_slot.parts.cache().advance_revision();
            }
            dropped
        });
        drop(dropped_parent_data);
    }
}

impl Drop for OwnedParts {
    #[inline]
    fn drop(&mut self) {
        self.retire();
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LivePartsSlot<'a> {
    chunk: &'a Rc<[PartsSlot]>,
    handle: PartsHandle,
}

impl<'a> LivePartsSlot<'a> {
    #[inline]
    pub(crate) fn parts(&self) -> &'a LayoutParts {
        &self.chunk[(self.handle.index().0 as usize) & (MAX_CHUNK_LEN - 1)].parts
    }

    #[inline]
    pub(crate) fn children(&self) -> Option<ChildSpan> {
        self.chunk[(self.handle.index().0 as usize) & (MAX_CHUNK_LEN - 1)]
            .children
            .get()
    }

    #[inline]
    pub(crate) fn pin(&self) -> PartsRef {
        PartsRef {
            chunk: Rc::clone(self.chunk),
            handle: self.handle,
        }
    }
}

// Short-lived handle that pins a slot's chunk `Rc` on the stack so layout
// and `SceneBuilder` read/write the slot across callbacks without holding
// any borrow of `PartsSlab`.
#[derive(Clone)]
pub(crate) struct PartsRef {
    chunk: Rc<[PartsSlot]>,
    handle: PartsHandle,
}

const _: () = assert!(size_of::<PartsRef>() <= 24, "PartsRef stays at most 24 B");

impl PartsRef {
    #[inline]
    pub(crate) fn handle(&self) -> PartsHandle {
        self.handle
    }

    #[inline]
    pub(crate) fn index(&self) -> PartsIndex {
        self.handle.index()
    }

    #[inline]
    pub(crate) fn slot(&self) -> &PartsSlot {
        &self.chunk[(self.handle.index().0 as usize) & (MAX_CHUNK_LEN - 1)]
    }

    #[inline]
    pub(crate) fn parts(&self) -> &LayoutParts {
        &self.slot().parts
    }

    #[inline]
    pub(crate) fn is_live(&self) -> bool {
        self.slot().generation.get() == self.handle.generation()
    }

    #[inline]
    pub(crate) fn child_span(&self) -> Option<ChildSpan> {
        self.slot().children.get()
    }

    #[inline]
    pub(crate) fn set_child_span(&self, span: Option<ChildSpan>) {
        self.slot().children.set(span);
    }
}

// One slot in a `PartsChunk`: `LayoutParts` (128 B) + generation (4 B) +
// optional child span offset (4 B) = 136 B with zero trailing padding.
#[repr(C)]
pub(crate) struct PartsSlot {
    pub(crate) parts: LayoutParts,
    pub(crate) generation: Cell<u32>,
    pub(crate) children: Cell<Option<ChildSpan>>,
}

const _: () = assert!(
    size_of::<PartsSlot>() <= 136,
    "PartsSlot stays at most 136 B"
);

impl PartsSlot {
    fn vacant(even_gen: u32) -> Self {
        debug_assert_eq!(even_gen & 1, 0, "vacant generation must be even");
        Self {
            parts: LayoutParts::new(LayoutRuntimeState::new(StoredMeasurePolicy::empty())),
            generation: Cell::new(even_gen),
            children: Cell::new(None),
        }
    }
}

// Cold allocation/reclaim bookkeeping kept parallel to `PartsSlab::slot_chunks`
// so hot reads only walk the dense 16-byte `Option<Rc<[PartsSlot]>>` table.
struct PartsChunkMeta {
    free: ChunkFreeBits,
    len: u16,
    allocated: u16,
    occupied: u16,
    max_even_gen: u32,
    in_free_queue: bool,
}

impl PartsChunkMeta {
    fn new(len: usize, watermark: u32) -> Self {
        Self {
            free: ChunkFreeBits::default(),
            len: u16::try_from(len).expect("chunk len fits in u16"),
            allocated: 0,
            occupied: 0,
            max_even_gen: watermark,
            in_free_queue: true,
        }
    }

    fn clear_free_slots(&mut self) {
        self.free.clear();
    }

    fn prepare_from_spare(&mut self, slots: &[PartsSlot], watermark: u32) {
        self.clear_free_slots();
        self.allocated = 0;
        self.occupied = 0;
        self.in_free_queue = true;
        if self.max_even_gen < watermark {
            self.max_even_gen = watermark;
        }
        for slot in slots {
            if slot.generation.get() < watermark {
                slot.generation.set(watermark);
            }
        }
    }

    #[inline]
    fn has_free_slot(&self) -> bool {
        !self.free.is_empty() || self.allocated < self.len
    }

    #[inline]
    fn take_free_slot(&mut self) -> Option<usize> {
        if let Some(slot_in_chunk) = self.free.pop() {
            return Some(slot_in_chunk);
        }
        let next = self.allocated as usize;
        if next < self.len as usize {
            self.allocated += 1;
            Some(next)
        } else {
            None
        }
    }

    #[inline]
    fn push_free_slot(&mut self, slot_in_chunk: usize) {
        self.free.set(slot_in_chunk);
    }
}

pub(crate) struct PartsSlab {
    slot_chunks: Vec<Option<Rc<[PartsSlot]>>>,
    chunk_meta: Vec<Option<PartsChunkMeta>>,
    free_chunks: Vec<u32>,
    spare: Option<(Rc<[PartsSlot]>, PartsChunkMeta)>,
    retired_chunk_watermark: u32,
    live_slots: usize,
}

impl PartsSlab {
    pub(crate) const fn new() -> Self {
        Self {
            slot_chunks: Vec::new(),
            chunk_meta: Vec::new(),
            free_chunks: Vec::new(),
            spare: None,
            retired_chunk_watermark: 0,
            live_slots: 0,
        }
    }

    // Fast path for `OwnedParts`, which exclusively owns its slot until
    // `retire()` takes the handle.
    #[inline]
    fn owned_chunk(&self, handle: PartsHandle) -> &Rc<[PartsSlot]> {
        let (chunk_id, slot_in_chunk) = split_index(handle.index().0);
        let chunk = self.slot_chunks[chunk_id]
            .as_ref()
            .expect("owned PartsHandle chunk must exist");
        debug_assert_eq!(
            chunk[slot_in_chunk].generation.get(),
            handle.generation(),
            "owned PartsHandle must be live"
        );
        chunk
    }

    #[inline]
    pub(crate) fn owned_slot(&self, handle: PartsHandle) -> &PartsSlot {
        let (chunk_id, slot_in_chunk) = split_index(handle.index().0);
        let chunk = self.slot_chunks[chunk_id]
            .as_ref()
            .expect("owned PartsHandle chunk must exist");
        let slot = &chunk[slot_in_chunk];
        debug_assert_eq!(
            slot.generation.get(),
            handle.generation(),
            "owned PartsHandle must be live"
        );
        slot
    }

    #[inline]
    fn owned_ref(&self, handle: PartsHandle) -> PartsRef {
        PartsRef {
            chunk: Rc::clone(self.owned_chunk(handle)),
            handle,
        }
    }

    #[inline]
    pub(crate) fn live_slot(&self, handle: PartsHandle) -> Option<&PartsSlot> {
        let (chunk_id, slot_in_chunk) = split_index(handle.index().0);
        let slots = self.slot_chunks.get(chunk_id)?.as_deref()?;
        let slot = slots.get(slot_in_chunk)?;
        (slot.generation.get() == handle.generation()).then_some(slot)
    }

    #[inline]
    pub(crate) fn is_live(&self, handle: PartsHandle) -> bool {
        self.live_slot(handle).is_some()
    }

    #[inline]
    pub(crate) fn live_chunk_and_slot(
        &self,
        handle: PartsHandle,
    ) -> Option<(&Rc<[PartsSlot]>, &PartsSlot)> {
        let (chunk_id, slot_in_chunk) = split_index(handle.index().0);
        let chunk = self.slot_chunks.get(chunk_id)?.as_ref()?;
        let slot = chunk.get(slot_in_chunk)?;
        (slot.generation.get() == handle.generation()).then_some((chunk, slot))
    }

    #[inline]
    pub(crate) fn pin_chunk(chunk: &Rc<[PartsSlot]>, handle: PartsHandle) -> PartsRef {
        PartsRef {
            chunk: Rc::clone(chunk),
            handle,
        }
    }

    #[inline]
    fn resolve_chunk(&self, index: PartsIndex) -> Option<(Rc<[PartsSlot]>, usize)> {
        let (chunk_id, slot_in_chunk) = split_index(index.0);
        let chunk = self.slot_chunks.get(chunk_id)?.as_ref()?;
        (slot_in_chunk < chunk.len()).then(|| (Rc::clone(chunk), slot_in_chunk))
    }

    pub(crate) fn allocate(&mut self, policy: StoredMeasurePolicy) -> PartsHandle {
        while let Some(&chunk_id_u32) = self.free_chunks.last() {
            let chunk_id = chunk_id_u32 as usize;
            let Some(meta) = self.chunk_meta.get_mut(chunk_id).and_then(Option::as_mut) else {
                self.free_chunks.pop();
                continue;
            };
            let slot_in_chunk = meta.take_free_slot().expect("queued chunk has a free slot");
            if !meta.has_free_slot() {
                meta.in_free_queue = false;
                self.free_chunks.pop();
            }
            return self.finish_allocate(chunk_id, slot_in_chunk, policy);
        }
        let chunk_id = self.allocate_chunk();
        let slot_in_chunk = self.chunk_meta[chunk_id]
            .as_mut()
            .expect("chunk allocated")
            .take_free_slot()
            .expect("new chunk has at least one slot");
        self.finish_allocate(chunk_id, slot_in_chunk, policy)
    }

    #[inline]
    fn finish_allocate(
        &mut self,
        chunk_id: usize,
        slot_in_chunk: usize,
        policy: StoredMeasurePolicy,
    ) -> PartsHandle {
        let meta = self.chunk_meta[chunk_id].as_mut().expect("chunk exists");
        meta.occupied += 1;
        self.live_slots += 1;
        let slots = self.slot_chunks[chunk_id].as_deref().expect("chunk exists");
        let slot = &slots[slot_in_chunk];
        let prev_even = slot.generation.get();
        let next_gen = next_live_gen(prev_even);
        slot.generation.set(next_gen.get());
        if !policy.is_empty() {
            slot.parts.runtime_state().borrow_mut().measure_policy = policy;
        }
        let index = PartsIndex(
            chunk_start(chunk_id) + u32::try_from(slot_in_chunk).expect("slot index fits in u32"),
        );
        PartsHandle::new(index, next_gen)
    }

    #[cold]
    #[inline(never)]
    fn allocate_chunk(&mut self) -> usize {
        debug_assert!(
            self.free_chunks.is_empty(),
            "allocate_chunk runs only after free_chunks empties"
        );
        let chunk_id = self
            .slot_chunks
            .iter()
            .position(Option::is_none)
            .unwrap_or_else(|| {
                let id = self.slot_chunks.len();
                self.slot_chunks.push(None);
                self.chunk_meta.push(None);
                id
            });
        let len = chunk_len(chunk_id);
        let watermark = self.retired_chunk_watermark;
        let (slots, meta) = if len == MAX_CHUNK_LEN
            && let Some((slots, mut meta)) = self.spare.take()
        {
            meta.prepare_from_spare(&slots, watermark);
            (slots, meta)
        } else {
            let slots: Rc<[PartsSlot]> = (0..len).map(|_| PartsSlot::vacant(watermark)).collect();
            (slots, PartsChunkMeta::new(len, watermark))
        };
        self.slot_chunks[chunk_id] = Some(slots);
        self.chunk_meta[chunk_id] = Some(meta);
        self.free_chunks
            .push(u32::try_from(chunk_id).expect("chunk id fits in u32"));
        chunk_id
    }

    // Publishes one cleaned retired slot back into its chunk's free list or
    // releases an emptied chunk. Returns any dropped chunk so the caller
    // drops its backing `Rc` outside the slab borrow.
    fn release_reclaimed_slot(
        &mut self,
        handle: PartsHandle,
        expected_retired_gen: u32,
    ) -> Option<Rc<[PartsSlot]>> {
        let (chunk_id, slot_in_chunk) = split_index(handle.index().0);
        let slots = self.slot_chunks.get(chunk_id)?.as_deref()?;
        if slots.get(slot_in_chunk)?.generation.get() != expected_retired_gen {
            return None;
        }
        let meta = self.chunk_meta.get_mut(chunk_id)?.as_mut()?;
        if meta.max_even_gen < expected_retired_gen {
            meta.max_even_gen = expected_retired_gen;
        }
        meta.occupied -= 1;
        self.live_slots -= 1;
        if meta.occupied == 0 {
            let empty_slots = self.slot_chunks[chunk_id].take().expect("chunk present");
            let mut empty_meta = self.chunk_meta[chunk_id].take().expect("meta present");
            if self.retired_chunk_watermark < empty_meta.max_even_gen {
                self.retired_chunk_watermark = empty_meta.max_even_gen;
            }
            while self.slot_chunks.last().is_some_and(Option::is_none) {
                self.slot_chunks.pop();
                self.chunk_meta.pop();
            }
            if self.live_slots == 0 {
                self.free_chunks.clear();
                if self.slot_chunks.capacity() > 16 {
                    self.slot_chunks.shrink_to(0);
                    self.chunk_meta.shrink_to(0);
                    self.free_chunks.shrink_to(0);
                }
            }
            if KEEP_SPARE_CHUNK && self.spare.is_none() && empty_slots.len() == MAX_CHUNK_LEN {
                empty_meta.clear_free_slots();
                empty_meta.allocated = 0;
                empty_meta.in_free_queue = false;
                self.spare = Some((empty_slots, empty_meta));
                return None;
            }
            return Some(empty_slots);
        }
        meta.push_free_slot(slot_in_chunk);
        if !meta.in_free_queue {
            meta.in_free_queue = true;
            self.free_chunks
                .push(u32::try_from(chunk_id).expect("chunk id fits in u32"));
        }
        None
    }

    pub(crate) fn compact_child_spans(&self, pool: &mut ChildSpanPool) {
        pool.compact_with(|rewrite| {
            for slots in self.slot_chunks.iter().flatten() {
                for slot in slots.iter() {
                    if (slot.generation.get() & 1) != 0
                        && let Some(old_span) = slot.children.get()
                    {
                        slot.children.set(Some(rewrite(old_span)));
                    }
                }
            }
        });
    }
}

// Unwind-safe depth guard covering measure, intrinsics and kept walks.
// While any guard is active, retired slots and child spans stay untouched
// and unavailable for reuse; exiting the outermost guard drains them all.
pub(crate) struct LayoutReadGuard {
    _not_send: PhantomData<Rc<()>>,
}

impl LayoutReadGuard {
    #[inline]
    pub(crate) fn enter() -> Self {
        thread_state::cells(|cells| {
            cells
                .layout_read_depth
                .set(cells.layout_read_depth.get() + 1);
        });
        Self {
            _not_send: PhantomData,
        }
    }
}

impl Drop for LayoutReadGuard {
    #[inline]
    fn drop(&mut self) {
        let should_drain = thread_state::cells(|cells| {
            let next = cells.layout_read_depth.get().saturating_sub(1);
            cells.layout_read_depth.set(next);
            next == 0
                && (cells.has_pending_parts_reclaim.get() || cells.has_deferred_child_spans.get())
        });
        if should_drain {
            drain_retired_parts();
        }
    }
}

#[inline]
pub(crate) fn debug_assert_layout_read_guard() {
    debug_assert!(
        thread_state::cells(|cells| cells.layout_read_depth.get() > 0),
        "layout parts/span read across callbacks must run under an active LayoutReadGuard"
    );
}

// Marks `slot` retired (odd -> even) so every handle fails immediately, and
// advances any bound parent's cache revision so active keep/measure passes
// notice the retired child. Returns `false` if already retired or reused.
fn mark_slot_retired(state: &UiThreadState, slot: &PartsSlot, handle: PartsHandle) -> bool {
    let current_gen = slot.generation.get();
    if current_gen != handle.generation() {
        return false;
    }
    slot.generation.set(next_retired_gen(current_gen));
    slot.parts.cache().advance_revision();
    if let Some(parent_handle) = slot.parts.record().parent()
        && let Ok(slab) = state.parts_slab.try_borrow()
        && let Some(parent_slot) = slab.live_slot(parent_handle)
    {
        parent_slot.parts.cache().advance_revision();
    }
    true
}

fn push_pending_reclaim(state: &UiThreadState, handle: PartsHandle) {
    state.pending_parts_reclaim.borrow_mut().push(handle);
    thread_state::cells(|cells| cells.has_pending_parts_reclaim.set(true));
}

fn retire_handle(handle: PartsHandle) {
    let _: Option<()> = thread_state::try_with(|state| {
        let resolved = {
            let Ok(slab) = state.parts_slab.try_borrow() else {
                push_pending_reclaim(state, handle);
                return;
            };
            slab.resolve_chunk(handle.index())
        };
        let Some((chunk, slot_in_chunk)) = resolved else {
            return;
        };
        if !mark_slot_retired(state, &chunk[slot_in_chunk], handle) {
            return;
        }

        let active_read = thread_state::cells(|cells| cells.layout_read_depth.get() > 0);
        if active_read {
            push_pending_reclaim(state, handle);
            return;
        }

        let (reclaimed, had_children) =
            reclaim_one_handle(state, handle, Some((chunk, slot_in_chunk)));
        if !reclaimed {
            push_pending_reclaim(state, handle);
            return;
        }
        // Drain any reentrant retirements triggered while dropping policy or
        // parent data, and compact `ChildSpanPool` when a large screen leaves.
        if thread_state::cells(|cells| {
            cells.layout_read_depth.get() == 0
                && (had_children
                    || cells.has_pending_parts_reclaim.get()
                    || cells.has_deferred_child_spans.get())
        }) {
            drain_pending_in_state(state);
        }
    });
}

#[cold]
#[inline(never)]
fn drain_retired_parts() {
    let _: Option<()> = thread_state::try_with(drain_pending_in_state);
}

#[cold]
#[inline(never)]
fn drain_pending_in_state(state: &UiThreadState) {
    let mut deferred_again: SmallVec<[PartsHandle; 4]> = SmallVec::new();
    while thread_state::cells(|cells| cells.layout_read_depth.get() == 0) {
        let next = {
            let mut pending = state.pending_parts_reclaim.borrow_mut();
            let next = pending.pop();
            if pending.is_empty() {
                thread_state::cells(|cells| cells.has_pending_parts_reclaim.set(false));
            }
            next
        };
        let Some(handle) = next else {
            break;
        };
        if !reclaim_one_handle(state, handle, None).0 {
            deferred_again.push(handle);
        }
    }
    if !deferred_again.is_empty() {
        state
            .pending_parts_reclaim
            .borrow_mut()
            .extend(deferred_again);
        thread_state::cells(|cells| cells.has_pending_parts_reclaim.set(true));
        return;
    }
    if thread_state::cells(|cells| cells.layout_read_depth.get() == 0) {
        let should_compact = if let Ok(mut pool) = state.child_spans.try_borrow_mut() {
            pool.flush_deferred_frees();
            pool.should_compact()
        } else {
            false
        };
        let slab_empty = state
            .parts_slab
            .try_borrow()
            .is_ok_and(|slab| slab.live_slots == 0);
        if slab_empty
            && let Ok(mut pending) = state.pending_parts_reclaim.try_borrow_mut()
            && pending.is_empty()
            && pending.capacity() > 64
        {
            pending.shrink_to(0);
        }
        if should_compact
            && !thread_state::cells(|cells| cells.has_pending_parts_reclaim.get())
            && let (Ok(slab), Ok(mut pool)) = (
                state.parts_slab.try_borrow(),
                state.child_spans.try_borrow_mut(),
            )
        {
            slab.compact_child_spans(&mut pool);
        }
    }
}

// Extracts the retired slot's measure policy and coordinator chain so their
// `Drop` impls run outside all slab and sparse-map borrows.
fn take_runtime_for_reclaim(
    state: &UiThreadState,
    slot: &PartsSlot,
    index: PartsIndex,
) -> Option<(StoredMeasurePolicy, crate::layout::CoordinatorChain)> {
    let mut rt = slot.parts.runtime_state().try_borrow_mut().ok()?;
    if rt.coordinator_chain.has_rare_inner_size() {
        let mut map = state.rare_chain_inner_sizes.try_borrow_mut().ok()?;
        map.remove(&index);
        rt.coordinator_chain.clear_rare_inner_size_flag();
    }
    let policy = std::mem::replace(&mut rt.measure_policy, StoredMeasurePolicy::empty());
    let chain = std::mem::take(&mut rt.coordinator_chain);
    Some((policy, chain))
}

// Releases a retired parent slot's child span and returns any detached
// child `SharedParentData` to drop outside slab and pool borrows.
fn detach_children_for_reclaim(
    state: &UiThreadState,
    slot: &PartsSlot,
    handle: PartsHandle,
    dropped_parent_data: &mut Vec<crate::modifier::SharedParentData>,
) -> Option<bool> {
    let Some(span) = slot.children.get() else {
        return Some(false);
    };
    let slab = state.parts_slab.try_borrow().ok()?;
    let mut pool = state.child_spans.try_borrow_mut().ok()?;
    slot.children.set(None);
    for &pair in pool.entries(span) {
        if let Some(child_handle) = decode_entry(pair)
            && let Some(child_slot) = slab.live_slot(child_handle)
            && child_slot.parts.record().parent() == Some(handle)
            && let Some(data) = child_slot.parts.record().release_taking_parent_data_in(
                child_handle.index(),
                state,
                &slab,
            )
        {
            dropped_parent_data.push(data);
        }
    }
    pool.free(span);
    Some(true)
}

// Clears the retired slot's own sparse map entries and child-record entry,
// pushing any extracted `SharedParentData` onto `dropped_parent_data`.
fn clear_sparse_entries_for_reclaim(
    state: &UiThreadState,
    slot: &PartsSlot,
    index: PartsIndex,
    dropped_parent_data: &mut Vec<crate::modifier::SharedParentData>,
) -> bool {
    if slot.parts.layout_state().has_rare() {
        let Ok(mut map) = state.rare_layout_cells.try_borrow_mut() else {
            return false;
        };
        map.remove(&index);
        slot.parts.layout_state().clear_rare_flag();
    }
    if slot.parts.layout_state().places_children_with_z_index() {
        let Ok(mut counts) = state.z_index_child_counts.try_borrow_mut() else {
            return false;
        };
        counts.remove(&index);
        slot.parts
            .layout_state()
            .set_places_children_with_z_index(false);
    }
    let Ok(slab) = state.parts_slab.try_borrow() else {
        return false;
    };
    let Some(own_data) = slot
        .parts
        .record()
        .try_start_over_for_reclaim(index, state, &slab)
    else {
        return false;
    };
    if let Some(data) = own_data {
        dropped_parent_data.push(data);
    }
    true
}

// Tears down one retired slot and returns `(reclaimed, had_children)`.
// Returns `(false, _)` if any `RefCell` needed for teardown is currently
// borrowed (each step is idempotent so retrying later finishes cleanly with
// no leaked or stale sparse entries).
fn reclaim_one_handle(
    state: &UiThreadState,
    handle: PartsHandle,
    resolved: Option<(Rc<[PartsSlot]>, usize)>,
) -> (bool, bool) {
    let (chunk, slot_in_chunk) = match resolved {
        Some(pair) => pair,
        None => {
            let Ok(slab) = state.parts_slab.try_borrow() else {
                return (false, false);
            };
            let Some(pair) = slab.resolve_chunk(handle.index()) else {
                return (true, false);
            };
            pair
        }
    };
    let slot = &chunk[slot_in_chunk];
    let live_gen = handle.generation();
    let expected_retired_gen = next_retired_gen(live_gen);
    if slot.generation.get() == live_gen {
        let _: bool = mark_slot_retired(state, slot, handle);
    }
    if slot.generation.get() != expected_retired_gen {
        return (true, false);
    }
    // Defer teardown while `parts_slab` is borrowed (shared or mutable) so
    // user `Drop` impls on policies or parent data never run under a slab borrow.
    if state.parts_slab.try_borrow_mut().is_err() {
        return (false, false);
    }

    let handle_index = handle.index();
    let Some((old_policy, old_chain)) = take_runtime_for_reclaim(state, slot, handle_index) else {
        return (false, false);
    };
    let mut dropped_parent_data = Vec::new();
    let Some(had_children) =
        detach_children_for_reclaim(state, slot, handle, &mut dropped_parent_data)
    else {
        drop(old_policy);
        drop(old_chain);
        return (false, false);
    };
    if !clear_sparse_entries_for_reclaim(state, slot, handle_index, &mut dropped_parent_data) {
        drop(old_policy);
        drop(old_chain);
        drop(dropped_parent_data);
        return (false, had_children);
    }

    slot.parts.layout_state().reset_for_reclaim();
    slot.parts.cache().reset_for_reclaim();

    // Drop callback-bearing values OUTSIDE all slab, runtime_state and map borrows.
    drop(old_policy);
    drop(old_chain);
    drop(dropped_parent_data);

    // Publish the freed index once (keeping `dropped_chunk` outside the borrow).
    let dropped_chunk = {
        let Ok(mut slab) = state.parts_slab.try_borrow_mut() else {
            return (false, had_children);
        };
        slab.release_reclaimed_slot(handle, expected_retired_gen)
    };
    drop(dropped_chunk);
    (true, had_children)
}

macro_rules! delegate_parts_dirt_methods {
    () => {
        fn mark_needs_measure(&self) {
            Self::mark_needs_measure(self);
        }

        fn needs_measure(&self) -> bool {
            Self::needs_measure(self)
        }

        fn mark_descendant_needs_layout(&self, measure: bool) {
            self.parts.mark_descendant_needs_layout(measure);
        }

        fn descendant_needs_layout(&self) -> bool {
            self.parts.descendant_needs_layout()
        }

        fn descendant_needs_measure(&self) -> bool {
            self.parts.descendant_needs_measure()
        }

        fn layout_dirty(&self) -> bool {
            self.parts.layout_dirty()
        }
    };
}
pub(crate) use delegate_parts_dirt_methods;
