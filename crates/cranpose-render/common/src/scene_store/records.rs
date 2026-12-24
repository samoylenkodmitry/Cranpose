// The fixed-size records of a scene store, one of each per row: what every
// walk reads, what damage and culling read, and what the scene update reads.

use std::num::NonZeroU32;

use cranpose_core::{NodeId, RecordId, SceneUpdate};
use cranpose_ui::Rect;

use super::Span;
use crate::graph::ProjectiveTransform;

/// What a record draws for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RecordKind {
    /// The layer of a layout node, with its children.
    Layer,
    /// The layer around a node's layer that holds the draws chained before
    /// the node's graphics layer.
    Wrapper,
    /// Part of one draw command's draws that a `DrawScope` transform or clip
    /// groups, in the phase they paint in among its node's own draws.
    DrawGroup,
    /// A layout node drawn in its parent's layer: a leaf with no layer
    /// properties, pointer handling or window origins to publish.
    Leaf,
}

// Which reach a record's rect stands for.
#[cfg(feature = "window-damage")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum ReachState {
    Empty = 0,
    Finite = 1,
    Unknown = 2,
}

// Where a record's unclipped own draws reach, packed alongside `ReachState`.
#[cfg(feature = "window-damage")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum OwnReachState {
    Empty = 0,
    SameAsReach = 1,
    SideRect = 2,
    Unknown = 3,
}

// What the store keeps of a row in one byte beside its flags. Bits 0..2 hold
// subtree reach. Bits 2..4 hold own-draw reach. Bit 4 marks whether the cached
// own-draw reach is current. Bit 5 marks a row whose raster cache hashes an
// update carried forward. Bit 6 marks a row whose side record holds a
// transform. Bit 7 marks a row whose last stamp named an owned leaf alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct RowStates(u8);

impl RowStates {
    pub(crate) const EMPTY: Self = Self(0);
    const HASHES_CARRIED: u8 = 1 << 5;
    const HAS_TRANSFORM: u8 = 1 << 6;
    const LEAF_STAMPED: u8 = 1 << 7;

    #[inline]
    pub(crate) fn has_transform(self) -> bool {
        self.0 & Self::HAS_TRANSFORM != 0
    }

    #[inline]
    pub(crate) fn mark_has_transform(&mut self) {
        self.0 |= Self::HAS_TRANSFORM;
    }

    // Whether the row had a transform, which it then forgets.
    #[inline]
    pub(crate) fn take_has_transform(&mut self) -> bool {
        let had = self.has_transform();
        self.0 &= !Self::HAS_TRANSFORM;
        had
    }

    #[inline]
    pub(crate) fn leaf_stamped(self) -> bool {
        self.0 & Self::LEAF_STAMPED != 0
    }

    pub(crate) fn mark_leaf_stamped(&mut self) {
        self.0 |= Self::LEAF_STAMPED;
    }

    pub(crate) fn forget_leaf_stamped(&mut self) {
        self.0 &= !Self::LEAF_STAMPED;
    }

    #[inline]
    pub(crate) fn hashes_carried(self) -> bool {
        self.0 & Self::HASHES_CARRIED != 0
    }

    #[inline]
    pub(crate) fn mark_hashes_carried(&mut self) {
        self.0 |= Self::HASHES_CARRIED;
    }

    #[inline]
    pub(crate) fn forget_hashes_carried(&mut self) {
        self.0 &= !Self::HASHES_CARRIED;
    }
}

#[cfg(feature = "window-damage")]
#[expect(
    clippy::multiple_inherent_impl,
    reason = "reach is kept for window damage alone"
)]
impl RowStates {
    const REACH_MASK: u8 = 0b11;
    const OWN_SHIFT: u8 = 2;
    const OWN_MASK: u8 = 0b11 << Self::OWN_SHIFT;
    const OWN_VALID: u8 = 1 << 4;

    #[inline]
    pub(crate) fn reach(self) -> ReachState {
        match self.0 & Self::REACH_MASK {
            0 => ReachState::Empty,
            1 => ReachState::Finite,
            _ => ReachState::Unknown,
        }
    }

    #[inline]
    pub(crate) fn set_reach(&mut self, state: ReachState) {
        self.0 = (self.0 & !Self::REACH_MASK) | (state as u8);
    }

    #[inline]
    pub(crate) fn own_reach(self) -> OwnReachState {
        match (self.0 & Self::OWN_MASK) >> Self::OWN_SHIFT {
            0 => OwnReachState::Empty,
            1 => OwnReachState::SameAsReach,
            2 => OwnReachState::SideRect,
            _ => OwnReachState::Unknown,
        }
    }

    #[inline]
    pub(crate) fn set_own_reach(&mut self, state: OwnReachState) {
        self.0 = (self.0 & !Self::OWN_MASK) | ((state as u8) << Self::OWN_SHIFT) | Self::OWN_VALID;
    }

    #[inline]
    pub(crate) fn own_valid(self) -> bool {
        (self.0 & Self::OWN_VALID) != 0
    }

    #[inline]
    pub(crate) fn invalidate_own(&mut self) {
        self.0 &= !Self::OWN_VALID;
    }
}

/// Facts about a record that its walks branch on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecordFlags(u16);

impl std::ops::BitOr for RecordFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl RecordFlags {
    /// The record cuts its content to its layer bounds.
    pub const CLIP_TO_BOUNDS: Self = Self(1);
    /// The record lies in a motion context such as an animated scroll.
    pub const MOTION_ANIMATED: Self = Self(1 << 1);
    /// The record moves its content as one translated block.
    pub const TRANSLATED_CONTENT: Self = Self(1 << 2);
    /// The record's node publishes live window origins: a text field's
    /// popup anchor, a scroll container's viewport rect.
    pub const ORIGIN_SINKS: Self = Self(1 << 3);
    /// The record casts an elevation shadow.
    pub const CASTS_SHADOW: Self = Self(1 << 4);
    /// The record draws its draws after its children: a draw group of the
    /// draws after the children.
    pub const AFTER_CHILDREN: Self = Self(1 << 5);
    /// The record has a graphics layer of its own.
    pub const HAS_GRAPHICS_LAYER: Self = Self(1 << 6);
    /// The record's layer bounds differ from its node rect.
    pub const HAS_LAYER_BOUNDS: Self = Self(1 << 7);
    // A change beneath the record left its reach to be worked out again.
    pub(crate) const REACH_STALE: Self = Self(1 << 8);
    // The update in progress made the record.
    pub(crate) const INSERTED: Self = Self(1 << 9);
    // The update in progress may have changed the record's own draws, which
    // its end compares with what they were.
    pub(crate) const REDRAW_PENDING: Self = Self(1 << 10);
    // The record keeps properties in the store's side slab.
    pub(crate) const HAS_PROPS: Self = Self(1 << 11);
    // The record is a leaf whose last redraw changed only where it reached
    // at the refresh before that redraw.
    pub(crate) const REDRAWN_WITHIN: Self = Self(1 << 12);
    // The record's own node runs an active motion context, independent of
    // what its ancestors inherit.
    pub(crate) const OWN_MOTION_ANIMATED: Self = Self(1 << 13);
    // The record's own content, properties, or placement changed in an update
    // after the one that created it.
    #[cfg(feature = "window-damage")]
    pub(crate) const MUTATED: Self = Self(1 << 14);
    // `warm[index].own_marks` holds the marks of this record's own draws as of
    // the last completed update (or the baseline snapshotted before the
    // current update's first mutation).
    #[cfg(feature = "window-damage")]
    pub(crate) const OWN_MARKS_HELD: Self = Self(1 << 15);
    // The flags that follow a redraw through its update, which the update's
    // end clears.
    #[cfg(feature = "window-damage")]
    pub(crate) const REDRAW_STATE: Self =
        Self(Self::REDRAW_PENDING.0 | Self::INSERTED.0 | Self::REDRAWN_WITHIN.0);
    // The flags the store keeps itself, which a flag write leaves.
    pub(crate) const STORE_KEPT: Self = Self(
        Self::HAS_PROPS.0
            | Self::HAS_GRAPHICS_LAYER.0
            | Self::HAS_LAYER_BOUNDS.0
            | Self::REACH_STALE.0
            | Self::REDRAWN_WITHIN.0
            | Self::INSERTED.0
            | Self::REDRAW_PENDING.0
            | if cfg!(feature = "window-damage") {
                (1 << 14) | (1 << 15)
            } else {
                0
            },
    );

    /// Whether every flag of `other` is set.
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// These flags with those of `other` set.
    #[must_use]
    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    // These flags of those of `other`.
    pub(crate) fn only(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// These flags with those of `other` cleared.
    #[must_use]
    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

#[derive(Clone, Copy, Debug)]
#[repr(C, align(32))]
pub(crate) struct TreeRecord {
    pub(crate) parent: Option<RecordId>,
    pub(crate) items: Span,
    pub(crate) kind: RecordKind,
    pub(crate) states: RowStates,
    pub(crate) flags: RecordFlags,
    pub(crate) content_rev: SceneUpdate,
    pub(crate) place_rev: SceneUpdate,
    pub(crate) subtree_rev: SceneUpdate,
    pub(crate) side: Option<SideId>,
}

// Without window damage a record keeps no reach, and two geometry rows fill
// what one fills with it.
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(feature = "window-damage", repr(C, align(32)))]
#[cfg_attr(not(feature = "window-damage"), repr(C, align(16)))]
pub(crate) struct GeoRecord {
    pub(crate) placement: [f32; 2],
    #[cfg(feature = "window-damage")]
    pub(crate) reach: Rect,
    pub(crate) size: [f32; 2],
}

const OFFSET_SCALE: f32 = 16.0;
const OFFSET_INV_SCALE: f32 = 1.0 / OFFSET_SCALE;

// Content offset packed as signed Q16 fixed-point (1/16 px, covering
// [-2047.9375, +2047.9375] exact). `RARE` spills non-Q16 or large offsets
// into `SceneStore::rare_content_offsets`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PackedOffset([i16; 2]);

impl PackedOffset {
    pub(crate) const ZERO: Self = Self([0, 0]);
    pub(crate) const RARE: Self = Self([i16::MIN, i16::MIN]);

    #[inline]
    fn encode_coord(value: f32) -> Option<i16> {
        if value.to_bits() == 0 {
            return Some(0);
        }
        if !value.is_finite() || value.to_bits() == (-0.0_f32).to_bits() {
            return None;
        }
        let scaled = value * OFFSET_SCALE;
        if !(f32::from(i16::MIN + 1)..=f32::from(i16::MAX)).contains(&scaled) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "scaled is bounds-checked to i16::MIN + 1..=i16::MAX and round-tripped"
        )]
        let q = scaled as i16;
        ((f32::from(q) * OFFSET_INV_SCALE).to_bits() == value.to_bits()).then_some(q)
    }

    #[inline]
    pub(crate) fn try_encode(offset: [f32; 2]) -> Option<Self> {
        if offset[0].to_bits() == 0 && offset[1].to_bits() == 0 {
            return Some(Self::ZERO);
        }
        Some(Self([
            Self::encode_coord(offset[0])?,
            Self::encode_coord(offset[1])?,
        ]))
    }

    #[inline]
    pub(crate) fn is_rare(self) -> bool {
        self == Self::RARE
    }

    #[inline]
    pub(crate) fn decode(self) -> [f32; 2] {
        if self.0 == [0, 0] {
            return [0.0, 0.0];
        }
        [
            f32::from(self.0[0]) * OFFSET_INV_SCALE,
            f32::from(self.0[1]) * OFFSET_INV_SCALE,
        ]
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WarmRecord {
    pub(crate) node: Option<RecordNode>,
    pub(crate) content_offset: PackedOffset,
    // The marks of the record's own draws as an update last left them.
    #[cfg(feature = "window-damage")]
    pub(crate) own_marks: Span,
}

#[cfg(feature = "window-damage")]
const _: () = assert!(
    size_of::<WarmRecord>() <= 16,
    "WarmRecord stays at most 16 B"
);
#[cfg(not(feature = "window-damage"))]
const _: () = assert!(size_of::<WarmRecord>() <= 8, "WarmRecord stays at most 8 B");

impl WarmRecord {
    pub(crate) fn new(node: Option<NodeId>) -> Self {
        Self {
            node: node.map(RecordNode::of),
            content_offset: PackedOffset::ZERO,
            #[cfg(feature = "window-damage")]
            own_marks: Span::default(),
        }
    }
}

// The node a record draws for, in 32 bits: a `NodeId` has no spare value,
// so the record keeps the id plus one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RecordNode(NonZeroU32);

impl RecordNode {
    pub(crate) fn of(node: NodeId) -> Self {
        Self(
            u32::try_from(node.0)
                .ok()
                .and_then(|id| id.checked_add(1))
                .and_then(NonZeroU32::new)
                .expect("a record's node id lies below u32::MAX"),
        )
    }

    pub(crate) fn id(self) -> NodeId {
        NodeId((self.0.get() - 1) as usize)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SideId(NonZeroU32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PropsId(NonZeroU32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TransformId(NonZeroU32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GraphicsLayerId(NonZeroU32);

macro_rules! slot_id {
    ($name:ident) => {
        impl $name {
            pub(crate) fn from_index(index: usize) -> Self {
                Self(
                    u32::try_from(index + 1)
                        .ok()
                        .and_then(NonZeroU32::new)
                        .expect("a store holds fewer than 2^32 - 1 entries of a kind"),
                )
            }

            pub(crate) fn index(self) -> usize {
                (self.0.get() - 1) as usize
            }
        }
    };
}

slot_id!(SideId);
slot_id!(PropsId);
slot_id!(TransformId);
slot_id!(GraphicsLayerId);

impl GeoRecord {
    pub(crate) fn node_rect(&self) -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            width: self.size[0],
            height: self.size[1],
        }
    }
}

// A walk reads a record's rows by its index: two rows fill a 64-byte cache
// line. A 32-bit target keeps a record's node in four bytes of the warm row.
const _: () = assert!(
    size_of::<TreeRecord>() == 32,
    "a tree record fills half a cache line"
);
#[cfg(feature = "window-damage")]
const _: () = assert!(
    size_of::<GeoRecord>() == 32,
    "a geometry record fills half a cache line"
);
#[cfg(not(feature = "window-damage"))]
const _: () = assert!(
    size_of::<GeoRecord>() == 16,
    "a geometry record fills a quarter of a cache line"
);
#[cfg(feature = "window-damage")]
const _: () = assert!(
    size_of::<WarmRecord>() <= 24,
    "WarmRecord stays at most 24 B"
);
#[cfg(not(feature = "window-damage"))]
const _: () = assert!(
    size_of::<WarmRecord>() <= 16,
    "WarmRecord stays at most 16 B without window-damage"
);

// Whether two pairs hold the same numbers, bit for bit.
pub(super) fn same_pair(a: [f32; 2], b: [f32; 2]) -> bool {
    a[0].to_bits() == b[0].to_bits() && a[1].to_bits() == b[1].to_bits()
}

// Whether two transforms hold the same numbers, bit for bit.
pub(super) fn same_bits(a: ProjectiveTransform, b: ProjectiveTransform) -> bool {
    let bits = |transform: ProjectiveTransform| {
        let [[a, b, c], [d, e, f], [g, h, i]] = transform.matrix();
        [
            a.to_bits(),
            b.to_bits(),
            c.to_bits(),
            d.to_bits(),
            e.to_bits(),
            f.to_bits(),
            g.to_bits(),
            h.to_bits(),
            i.to_bits(),
        ]
    };
    bits(a) == bits(b)
}
