// Values of one kind a store keeps by index, the index of a removed one
// going to the next one put in. Small hot slabs keep a flat `Vec` for direct
// single-lookup indexing, while large per-tile slabs (`ChunkedSlab`) use
// fixed-size chunks past the first to avoid power-of-two growth slack.

use std::ops::{Index, IndexMut};

use cranpose_core::collections::growth_slack::GrowthSlack;

const SLAB_CHUNK_SHIFT: usize = 10;
const SLAB_CHUNK_LEN: usize = 1 << SLAB_CHUNK_SHIFT;
const SLAB_CHUNK_MASK: usize = SLAB_CHUNK_LEN - 1;
const FIRST_CHUNK_ROOM: usize = 16;

#[inline]
const fn chunk_pos(index: usize) -> (usize, usize) {
    (index >> SLAB_CHUNK_SHIFT, index & SLAB_CHUNK_MASK)
}

pub(crate) trait SlabSlots<T>: Default {
    fn len(&self) -> usize;
    fn push(&mut self, value: Option<T>) -> usize;
    fn entry(&self, index: usize) -> Option<&T>;
    fn entry_mut(&mut self, index: usize) -> Option<&mut Option<T>>;
    fn slot_ref(&self, index: usize) -> Option<&T>;
    fn slot_mut(&mut self, index: usize) -> &mut Option<T>;
    fn clear(&mut self);
    fn heap_bytes(&self) -> usize;
    fn trim_growth_slack(&mut self);
    fn cut_free_tail(&mut self) -> bool;
}

#[derive(Clone)]
pub(crate) struct FlatSlots<T>(Vec<Option<T>>);

impl<T> Default for FlatSlots<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> SlabSlots<T> for FlatSlots<T> {
    #[inline]
    fn len(&self) -> usize {
        self.0.len()
    }

    #[inline]
    fn push(&mut self, value: Option<T>) -> usize {
        let index = self.0.len();
        self.0.push(value);
        index
    }

    #[inline]
    fn entry(&self, index: usize) -> Option<&T> {
        self.0.get(index)?.as_ref()
    }

    #[inline]
    fn entry_mut(&mut self, index: usize) -> Option<&mut Option<T>> {
        self.0.get_mut(index)
    }

    #[inline]
    fn slot_ref(&self, index: usize) -> Option<&T> {
        self.0[index].as_ref()
    }

    #[inline]
    fn slot_mut(&mut self, index: usize) -> &mut Option<T> {
        &mut self.0[index]
    }

    fn clear(&mut self) {
        self.0.clear();
    }

    fn heap_bytes(&self) -> usize {
        self.0.capacity() * size_of::<Option<T>>()
    }

    fn trim_growth_slack(&mut self) {
        self.0.trim_growth_slack();
    }

    fn cut_free_tail(&mut self) -> bool {
        let keep = self
            .0
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |i| i + 1);
        if keep == self.0.len() {
            return false;
        }
        // The cut entries are empty: a truncate would drop each of them with
        // the drop code of the entry type, which every slab would repeat.
        std::mem::forget(self.0.drain(keep..));
        true
    }
}

// The entries past the first chunk lie in `later`, which stays empty until the
// first chunk is full.
#[derive(Clone)]
pub(crate) struct ChunkedSlots<T> {
    first: Vec<Option<T>>,
    later: Vec<Vec<Option<T>>>,
}

impl<T> Default for ChunkedSlots<T> {
    fn default() -> Self {
        Self {
            first: Vec::new(),
            later: Vec::new(),
        }
    }
}

impl<T> ChunkedSlots<T> {
    #[inline]
    fn chunk(&self, chunk: usize) -> Option<&Vec<Option<T>>> {
        match chunk.checked_sub(1) {
            None => Some(&self.first),
            Some(later) => self.later.get(later),
        }
    }

    #[inline]
    fn chunk_mut(&mut self, chunk: usize) -> Option<&mut Vec<Option<T>>> {
        match chunk.checked_sub(1) {
            None => Some(&mut self.first),
            Some(later) => self.later.get_mut(later),
        }
    }
}

impl<T> SlabSlots<T> for ChunkedSlots<T> {
    #[inline]
    fn len(&self) -> usize {
        match self.later.last() {
            None => self.first.len(),
            Some(last) => self.later.len() * SLAB_CHUNK_LEN + last.len(),
        }
    }

    fn push(&mut self, value: Option<T>) -> usize {
        let index = self.len();
        let (chunk, offset) = chunk_pos(index);
        if index == 0 {
            self.first.reserve_exact(FIRST_CHUNK_ROOM);
        } else if offset == 0 {
            self.later.push(Vec::with_capacity(SLAB_CHUNK_LEN));
        }
        self.chunk_mut(chunk)
            .expect("a chunk was just ensured")
            .push(value);
        index
    }

    #[inline]
    fn entry(&self, index: usize) -> Option<&T> {
        let (chunk, offset) = chunk_pos(index);
        self.chunk(chunk)?.get(offset)?.as_ref()
    }

    #[inline]
    fn entry_mut(&mut self, index: usize) -> Option<&mut Option<T>> {
        let (chunk, offset) = chunk_pos(index);
        self.chunk_mut(chunk)?.get_mut(offset)
    }

    #[inline]
    fn slot_ref(&self, index: usize) -> Option<&T> {
        let (chunk, offset) = chunk_pos(index);
        self.chunk(chunk).expect("an entry lies in a chunk")[offset].as_ref()
    }

    #[inline]
    fn slot_mut(&mut self, index: usize) -> &mut Option<T> {
        let (chunk, offset) = chunk_pos(index);
        &mut self.chunk_mut(chunk).expect("an entry lies in a chunk")[offset]
    }

    fn clear(&mut self) {
        self.first = Vec::new();
        self.later.clear();
    }

    fn heap_bytes(&self) -> usize {
        let entries = self.first.capacity() + self.later.iter().map(Vec::capacity).sum::<usize>();
        self.later.capacity() * size_of::<Vec<Option<T>>>() + entries * size_of::<Option<T>>()
    }

    fn trim_growth_slack(&mut self) {
        self.later.trim_growth_slack();
        self.later
            .last_mut()
            .unwrap_or(&mut self.first)
            .trim_growth_slack();
    }

    fn cut_free_tail(&mut self) -> bool {
        let mut cut = false;
        loop {
            let last = self.later.last_mut().unwrap_or(&mut self.first);
            let keep = last.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
            if keep < last.len() {
                std::mem::forget(last.drain(keep..));
                cut = true;
            }
            if keep > 0 || self.later.pop().is_none() {
                return cut;
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct Slab<T, S = FlatSlots<T>> {
    slots: S,
    free: Vec<u32>,
    _marker: std::marker::PhantomData<T>,
}

pub(crate) type ChunkedSlab<T> = Slab<T, ChunkedSlots<T>>;

impl<T, S: SlabSlots<T>> Default for Slab<T, S> {
    fn default() -> Self {
        Self {
            slots: S::default(),
            free: Vec::new(),
            _marker: std::marker::PhantomData,
        }
    }
}

impl<T, S: SlabSlots<T>> Slab<T, S> {
    pub(crate) fn insert(&mut self, value: T) -> usize {
        match self.free.pop() {
            Some(index) => {
                let index = index as usize;
                *self.slots.slot_mut(index) = Some(value);
                index
            }
            None => self.slots.push(Some(value)),
        }
    }

    // Drops the entry at `index` where it lies, which a move out would copy
    // first.
    pub(crate) fn remove(&mut self, index: usize) {
        let Some(entry) = self.slots.entry_mut(index) else {
            return;
        };
        if entry.is_none() {
            return;
        }
        *entry = None;
        self.free
            .push(u32::try_from(index).expect("fewer than 2^32 entries"));
    }

    // Takes the entry at `index` out; its index goes to the next one put in.
    pub(crate) fn take(&mut self, index: usize) -> Option<T> {
        let value = self.slots.entry_mut(index)?.take()?;
        self.free
            .push(u32::try_from(index).expect("fewer than 2^32 entries"));
        Some(value)
    }

    // Takes the entry at `index` out while its index stays its own: no
    // other entry takes the index before `put` fills it again.
    pub(crate) fn lend(&mut self, index: usize) -> Option<T> {
        self.slots.entry_mut(index)?.take()
    }

    // Fills the entry at `index`, which `lend` took out.
    pub(crate) fn put(&mut self, index: usize, value: T) {
        *self.slots.slot_mut(index) = Some(value);
    }

    // Takes an index for a value that `put` fills later: no other entry
    // takes the index before.
    pub(crate) fn reserve(&mut self) -> usize {
        match self.free.pop() {
            Some(index) => index as usize,
            None => self.slots.push(None),
        }
    }

    // The entry at `index`, `None` for a free one.
    #[inline]
    pub(crate) fn slot(&self, index: usize) -> Option<&T> {
        self.slots.entry(index)
    }

    #[inline]
    pub(crate) fn slot_mut(&mut self, index: usize) -> Option<&mut T> {
        self.slots.entry_mut(index)?.as_mut()
    }

    // The slots the slab holds, free ones among them.
    pub(crate) fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.slots.heap_bytes() + self.free.capacity() * size_of::<u32>()
    }

    // Lets go of every entry, and of the room of the free list, which no
    // removal takes again.
    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.free = Vec::new();
    }

    pub(crate) fn trim_growth_slack(&mut self) {
        self.slots.trim_growth_slack();
    }

    // Cuts the empty entries at the end, so the room they took can go.
    pub(crate) fn cut_free_tail(&mut self) {
        if self.slots.cut_free_tail() {
            cut_free_list(&mut self.free, self.slots.len());
        }
    }
}

impl<T> Slab<T, FlatSlots<T>> {
    pub(crate) fn values(&self) -> impl Iterator<Item = &T> {
        self.slots.0.iter().flatten()
    }
}

impl<T> Slab<T, ChunkedSlots<T>> {
    pub(crate) fn values(&self) -> impl Iterator<Item = &T> {
        std::iter::once(&self.slots.first)
            .chain(&self.slots.later)
            .flat_map(|chunk| chunk.iter().flatten())
    }
}

// Drops the free indices a cut took the entries of. Out of line, one copy
// for every slab: a trim runs at rest.
#[inline(never)]
fn cut_free_list(free: &mut Vec<u32>, len: usize) {
    free.retain(|&index| (index as usize) < len);
    free.trim_growth_slack();
}

impl<T, S: SlabSlots<T>> Index<usize> for Slab<T, S> {
    type Output = T;

    #[inline]
    fn index(&self, index: usize) -> &T {
        self.slots
            .slot_ref(index)
            .expect("a live handle names a present entry")
    }
}

impl<T, S: SlabSlots<T>> IndexMut<usize> for Slab<T, S> {
    #[inline]
    fn index_mut(&mut self, index: usize) -> &mut T {
        self.slots
            .slot_mut(index)
            .as_mut()
            .expect("a live handle names a present entry")
    }
}
