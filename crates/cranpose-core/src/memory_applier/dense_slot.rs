use std::mem::size_of;

use crate::Node;

pub(super) const BOXED_SLAB: u8 = u8::MAX - 2;
const LENT_SLAB: u8 = u8::MAX - 1;
const EMPTY_SLAB: u8 = u8::MAX;
pub(super) const MAX_SLAB_INDEX: u32 = (1 << 24) - 1;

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
    pub(super) const fn slab_in_bounds(slab: u8, index: u32) -> Self {
        debug_assert!(slab < BOXED_SLAB, "slab id collides with sentinel");
        debug_assert!(index <= MAX_SLAB_INDEX, "slab slot index overflow");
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
