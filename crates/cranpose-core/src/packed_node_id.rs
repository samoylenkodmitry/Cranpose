//! An optional [`NodeId`] kept in four bytes, using [`u32::MAX`] for `None`.

use crate::NodeId;

/// An `Option<NodeId>` in four bytes (`u32::MAX` stands for `None`).
///
/// [`crate::MemoryApplier`] enforces that every live node id fits in `u32`
/// below `u32::MAX`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PackedNodeId(u32);

const _: () = assert!(size_of::<PackedNodeId>() == 4, "PackedNodeId stays 4 B");

// The id that stands for none.
const NONE: u32 = u32::MAX;

impl PackedNodeId {
    /// No node.
    pub const NONE: Self = Self(NONE);

    /// `id` in four bytes.
    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the assert bounds id.0 below u32::MAX"
    )]
    pub const fn new(id: Option<NodeId>) -> Self {
        match id {
            Some(id) => {
                assert!(id.0 < NONE as usize, "node id exceeds 32-bit packed range");
                Self(id.0 as u32)
            }
            None => Self(NONE),
        }
    }

    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the branch bounds id.0 below u32::MAX"
    )]
    pub(crate) fn from_live(id: Option<NodeId>) -> Self {
        match id {
            Some(id) if id.0 < NONE as usize => Self(id.0 as u32),
            Some(_) => panic_packed_node_id_overflow(),
            None => Self(NONE),
        }
    }

    #[inline]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the branch bounds id.0 below u32::MAX"
    )]
    pub(crate) fn from_live_some(id: NodeId) -> Self {
        if id.0 < NONE as usize {
            Self(id.0 as u32)
        } else {
            panic_packed_node_id_overflow()
        }
    }

    // Packs a live id already proven strictly below `u32::MAX`.
    #[inline]
    pub(crate) const fn from_bounded_u32(raw: u32) -> Self {
        debug_assert!(raw < NONE, "bounded packed node id must be below u32::MAX");
        Self(raw)
    }

    /// The id, `None` for no node.
    #[inline]
    pub fn get(self) -> Option<NodeId> {
        // With `then_some`, LLVM compiles the composer's group opening five
        // instructions longer a group.
        Some(self.0)
            .filter(|&id| id != NONE)
            .map(|id| NodeId(id as usize))
    }

    // Whether this packed id matches `id` without constructing an `Option<NodeId>`.
    #[inline]
    pub(crate) const fn matches(self, id: Option<NodeId>) -> bool {
        match id {
            Some(id) => self.0 != NONE && (self.0 as usize) == id.0,
            None => self.0 == NONE,
        }
    }
}

impl From<Option<NodeId>> for PackedNodeId {
    fn from(id: Option<NodeId>) -> Self {
        Self::new(id)
    }
}

impl std::fmt::Debug for PackedNodeId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(formatter)
    }
}

#[cold]
#[inline(never)]
fn panic_packed_node_id_overflow() -> ! {
    panic!("node id exceeds 32-bit packed range");
}
