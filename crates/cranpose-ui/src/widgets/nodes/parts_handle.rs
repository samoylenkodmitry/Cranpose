//! Target-tuned layout storage constants and generational `PartsHandle`.
//!
//! All `target_os = "espidf"` sizing and handle-packing differences live here
//! so `parts_slab`, `child_span_pool` and `layout_node_registry` run the same
//! code on every platform:
//! - Desktop, mobile, web and CranOS use an 8 B `(u32 index, NonZeroU32 gen)`
//!   handle, 256-slot (64-bit) or 64-slot (32-bit) chunks, and 256-node
//!   registry pages.
//! - `target_os = "espidf"` packs a 14-bit index (up to 16,384 concurrent
//!   layout nodes) and 18-bit odd generation into one `NonZeroU32` (4 B),
//!   caps chunks at 8 slots with no spare chunk, grows `ChildSpanPool` in
//!   fixed 32-word steps, and uses 32-node (132 B, align 4) registry blocks.

use std::{marker::PhantomData, num::NonZeroU32, rc::Rc};

use super::LayoutParts;
use crate::thread_state;

#[cfg(target_os = "espidf")]
pub(crate) const PARTS_HANDLE_WORDS: usize = 1;
#[cfg(not(target_os = "espidf"))]
pub(crate) const PARTS_HANDLE_WORDS: usize = 2;

pub(crate) type ChildSpanEntry = [u32; PARTS_HANDLE_WORDS];

#[cfg(target_os = "espidf")]
pub(super) const PARTS_FIRST_CHUNK_LEN: usize = 8;
#[cfg(not(target_os = "espidf"))]
pub(super) const PARTS_FIRST_CHUNK_LEN: usize = 4;

#[cfg(target_os = "espidf")]
pub(super) const PARTS_CHUNK_MAX_LEN: usize = 8;
#[cfg(all(not(target_os = "espidf"), target_pointer_width = "32"))]
pub(super) const PARTS_CHUNK_MAX_LEN: usize = 64;
#[cfg(all(not(target_os = "espidf"), not(target_pointer_width = "32")))]
pub(super) const PARTS_CHUNK_MAX_LEN: usize = 256;

#[cfg(target_os = "espidf")]
pub(super) const PARTS_KEEP_SPARE_CHUNK: bool = false;
#[cfg(not(target_os = "espidf"))]
pub(super) const PARTS_KEEP_SPARE_CHUNK: bool = true;

#[cfg(target_os = "espidf")]
pub(super) const CHILD_SPAN_COMPACT_MIN_WORDS: usize = 64;
#[cfg(not(target_os = "espidf"))]
pub(super) const CHILD_SPAN_COMPACT_MIN_WORDS: usize = 1024;

// `Some(step)` grows `ChildSpanPool::words` in fixed-size steps instead of
// power-of-two `Vec` doubling.
#[cfg(target_os = "espidf")]
pub(super) const CHILD_SPAN_GROW_STEP_WORDS: Option<usize> = Some(32);
#[cfg(not(target_os = "espidf"))]
pub(super) const CHILD_SPAN_GROW_STEP_WORDS: Option<usize> = None;

#[cfg(not(target_os = "espidf"))]
pub(super) const REGISTRY_BLOCK_LEN: usize = 64;
#[cfg(not(target_os = "espidf"))]
pub(super) const REGISTRY_BLOCK_SHIFT: u32 = 6;
#[cfg(not(target_os = "espidf"))]
pub(super) const REGISTRY_BLOCKS_PER_PAGE: usize = 4;
#[cfg(not(target_os = "espidf"))]
pub(super) const REGISTRY_INLINE_PAGES: usize = 32;
#[cfg(not(target_os = "espidf"))]
pub(super) type RegistryBlockMask = u64;

#[cfg(target_os = "espidf")]
pub(super) const REGISTRY_BLOCK_LEN: usize = 32;
#[cfg(target_os = "espidf")]
pub(super) const REGISTRY_BLOCK_SHIFT: u32 = 5;
#[cfg(target_os = "espidf")]
pub(super) const REGISTRY_BLOCKS_PER_PAGE: usize = 1;
#[cfg(target_os = "espidf")]
pub(super) const REGISTRY_INLINE_PAGES: usize = 8;
#[cfg(target_os = "espidf")]
pub(super) type RegistryBlockMask = u32;

// 14-bit slot index (0..16384) + 18-bit odd generation (131,072 live cycles)
// packed into one `NonZeroU32` on `target_os = "espidf"`. Compiled in tests
// too so host CI exercises the exact bit split and boundary panic.
#[cfg(any(target_os = "espidf", test))]
const ESPIDF_INDEX_BITS: u32 = 14;
#[cfg(any(target_os = "espidf", test))]
pub(in crate::widgets::nodes) const ESPIDF_MAX_SLOTS: u32 = 1 << ESPIDF_INDEX_BITS;
#[cfg(any(target_os = "espidf", test))]
const ESPIDF_INDEX_MASK: u32 = ESPIDF_MAX_SLOTS - 1;
#[cfg(any(target_os = "espidf", test))]
pub(in crate::widgets::nodes) const ESPIDF_GEN_MASK: u32 = (1 << (32 - ESPIDF_INDEX_BITS)) - 1;

#[cfg(any(target_os = "espidf", test))]
#[inline]
pub(in crate::widgets::nodes) fn pack_espidf_handle(index: u32, generation: u32) -> NonZeroU32 {
    assert!(
        index < ESPIDF_MAX_SLOTS,
        "espidf PartsSlab exceeded limit of {ESPIDF_MAX_SLOTS} concurrent layout nodes (index {index})"
    );
    debug_assert!(
        generation <= ESPIDF_GEN_MASK && (generation & 1) == 1,
        "espidf live generation must be odd and fit in 18 bits"
    );
    NonZeroU32::new((generation << ESPIDF_INDEX_BITS) | index)
        .expect("non-zero odd generation makes packed handle non-zero")
}

#[cfg(any(target_os = "espidf", test))]
#[inline]
pub(in crate::widgets::nodes) fn unpack_espidf_handle(packed: NonZeroU32) -> (u32, u32) {
    let raw = packed.get();
    (raw & ESPIDF_INDEX_MASK, raw >> ESPIDF_INDEX_BITS)
}

#[cfg(any(target_os = "espidf", test))]
#[inline]
pub(in crate::widgets::nodes) fn next_espidf_retired_gen(live_gen: u32) -> u32 {
    live_gen.wrapping_add(1) & ESPIDF_GEN_MASK
}

#[cfg(any(target_os = "espidf", test))]
#[inline]
pub(in crate::widgets::nodes) fn next_espidf_live_gen(prev_even: u32) -> NonZeroU32 {
    debug_assert_eq!(prev_even & 1, 0, "free slot must have even generation");
    NonZeroU32::new(prev_even.wrapping_add(1) & ESPIDF_GEN_MASK)
        .expect("odd 18-bit generation is non-zero")
}

// Inline bitset of recycled slots inside a `PartsChunk` (zero heap allocation
// on every target: `[u64; 4]` for 256 slots, `[u64; 1]` for 64, `u16` for 8).
#[cfg(target_os = "espidf")]
#[derive(Default)]
pub(super) struct ChunkFreeBits(u16);

#[cfg(not(target_os = "espidf"))]
const CHUNK_FREE_WORDS: usize = PARTS_CHUNK_MAX_LEN.div_ceil(64);

#[cfg(not(target_os = "espidf"))]
#[derive(Default)]
pub(super) struct ChunkFreeBits([u64; CHUNK_FREE_WORDS]);

impl ChunkFreeBits {
    #[inline]
    pub(super) fn clear(&mut self) {
        #[cfg(target_os = "espidf")]
        {
            self.0 = 0;
        }
        #[cfg(not(target_os = "espidf"))]
        {
            self.0 = [0; CHUNK_FREE_WORDS];
        }
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        #[cfg(target_os = "espidf")]
        {
            self.0 == 0
        }
        #[cfg(not(target_os = "espidf"))]
        {
            self.0.iter().all(|&word| word == 0)
        }
    }

    #[inline]
    pub(super) fn set(&mut self, slot_in_chunk: usize) {
        debug_assert!(
            slot_in_chunk < PARTS_CHUNK_MAX_LEN,
            "chunk slot index within chunk max length"
        );
        #[cfg(target_os = "espidf")]
        {
            self.0 |= 1u16 << slot_in_chunk;
        }
        #[cfg(not(target_os = "espidf"))]
        {
            self.0[slot_in_chunk >> 6] |= 1u64 << (slot_in_chunk & 63);
        }
    }

    #[inline]
    pub(super) fn pop(&mut self) -> Option<usize> {
        #[cfg(target_os = "espidf")]
        {
            if self.0 == 0 {
                return None;
            }
            let slot = self.0.trailing_zeros() as usize;
            self.0 &= !(1u16 << slot);
            Some(slot)
        }
        #[cfg(not(target_os = "espidf"))]
        {
            for (word_idx, word) in self.0.iter_mut().enumerate() {
                if *word != 0 {
                    let bit = word.trailing_zeros() as usize;
                    *word &= !(1u64 << bit);
                    return Some((word_idx << 6) | bit);
                }
            }
            None
        }
    }
}

// Dense slot index into the current thread's `PartsSlab`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PartsIndex(pub(crate) u32);

#[inline]
pub(super) fn next_retired_gen(live_gen: u32) -> u32 {
    #[cfg(target_os = "espidf")]
    {
        next_espidf_retired_gen(live_gen)
    }
    #[cfg(not(target_os = "espidf"))]
    {
        live_gen.wrapping_add(1)
    }
}

#[inline]
pub(super) fn next_live_gen(prev_even: u32) -> NonZeroU32 {
    #[cfg(target_os = "espidf")]
    {
        next_espidf_live_gen(prev_even)
    }
    #[cfg(not(target_os = "espidf"))]
    {
        debug_assert_eq!(prev_even & 1, 0, "free slot must have even generation");
        NonZeroU32::new(prev_even.wrapping_add(1)).expect("live generation is non-zero odd")
    }
}

// Thread-bound generational handle to one `LayoutParts` slot (`Option` uses
// the `NonZeroU32` niche so `Option<PartsHandle>` keeps the same size).
#[cfg(not(target_os = "espidf"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PartsHandle {
    index: PartsIndex,
    generation: NonZeroU32,
    _not_send: PhantomData<Rc<()>>,
}

#[cfg(target_os = "espidf")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct PartsHandle {
    packed: NonZeroU32,
    _not_send: PhantomData<Rc<()>>,
}

#[cfg(not(target_os = "espidf"))]
const _: () = assert!(size_of::<PartsHandle>() == 8, "PartsHandle stays 8 B");
#[cfg(not(target_os = "espidf"))]
const _: () = assert!(
    size_of::<Option<PartsHandle>>() == 8,
    "Option<PartsHandle> stays 8 B"
);
#[cfg(target_os = "espidf")]
const _: () = assert!(
    size_of::<PartsHandle>() == 4,
    "espidf PartsHandle stays 4 B"
);
#[cfg(target_os = "espidf")]
const _: () = assert!(
    size_of::<Option<PartsHandle>>() == 4,
    "espidf Option<PartsHandle> stays 4 B"
);

impl std::fmt::Debug for PartsHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PartsHandle")
            .field("index", &self.index().0)
            .field("generation", &self.generation())
            .finish()
    }
}

impl PartsHandle {
    #[inline]
    pub(super) fn new(index: PartsIndex, generation: NonZeroU32) -> Self {
        #[cfg(not(target_os = "espidf"))]
        {
            Self {
                index,
                generation,
                _not_send: PhantomData,
            }
        }
        #[cfg(target_os = "espidf")]
        {
            Self {
                packed: pack_espidf_handle(index.0, generation.get()),
                _not_send: PhantomData,
            }
        }
    }

    #[inline]
    pub(crate) fn index(self) -> PartsIndex {
        #[cfg(not(target_os = "espidf"))]
        {
            self.index
        }
        #[cfg(target_os = "espidf")]
        {
            PartsIndex(unpack_espidf_handle(self.packed).0)
        }
    }

    #[inline]
    pub(super) fn generation(self) -> u32 {
        #[cfg(not(target_os = "espidf"))]
        {
            self.generation.get()
        }
        #[cfg(target_os = "espidf")]
        {
            unpack_espidf_handle(self.packed).1
        }
    }

    #[inline]
    pub(crate) fn to_raw(self) -> ChildSpanEntry {
        #[cfg(not(target_os = "espidf"))]
        {
            [self.index.0, self.generation.get()]
        }
        #[cfg(target_os = "espidf")]
        {
            [self.packed.get()]
        }
    }

    #[inline]
    pub(crate) fn from_raw(raw: ChildSpanEntry) -> Option<Self> {
        #[cfg(not(target_os = "espidf"))]
        {
            NonZeroU32::new(raw[1]).map(|generation| Self::new(PartsIndex(raw[0]), generation))
        }
        #[cfg(target_os = "espidf")]
        {
            NonZeroU32::new(raw[0]).map(|packed| Self {
                packed,
                _not_send: PhantomData,
            })
        }
    }

    #[inline]
    pub(crate) fn with_live<R>(self, f: impl FnOnce(&LayoutParts, PartsIndex) -> R) -> Option<R> {
        let index = self.index();
        thread_state::with_state(|state| {
            let slab = state.parts_slab.borrow();
            let slot = slab.live_slot(self)?;
            Some(f(&slot.parts, index))
        })
    }
}
