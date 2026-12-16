//! The measurement cache of a layout node and its dirty flags.

use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
};

use cranpose_core::PackedU64;
use cranpose_ui_layout::{AxisHold, BoundRange, Constraints, ConstraintsHold};

use super::layout_dirt::{DescendantDirt, LayoutDirt};
use crate::layout::MeasuredNode;

// One axis `min` bound encoded relative to incoming `min` constraint and `size`.
#[derive(Clone, Copy)]
#[repr(u8)]
enum CompactMin {
    UpToSize = 0,
    ExactSize = 1,
    ExactConstraintMin = 2,
}

impl CompactMin {
    fn pack(range: BoundRange, min: f32, size: f32) -> Option<Self> {
        if range == BoundRange::up_to(size) {
            Some(Self::UpToSize)
        } else if range == BoundRange::exactly(size) {
            Some(Self::ExactSize)
        } else if range == BoundRange::exactly(min) {
            Some(Self::ExactConstraintMin)
        } else {
            None
        }
    }

    fn from_bits(bits: u8) -> Self {
        match bits {
            0 => Self::UpToSize,
            1 => Self::ExactSize,
            _ => Self::ExactConstraintMin,
        }
    }

    fn unpack(self, min: f32, size: f32) -> BoundRange {
        match self {
            Self::UpToSize => BoundRange::up_to(size),
            Self::ExactSize => BoundRange::exactly(size),
            Self::ExactConstraintMin => BoundRange::exactly(min),
        }
    }
}

// One axis `max` bound encoded with at most one extra `f32`.
#[derive(Clone, Copy)]
#[repr(u8)]
enum CompactMaxKind {
    FromSize = 0,
    FromVal = 1,
    SizeToVal = 2,
    ExactVal = 3,
    ExactMax = 4,
}

impl CompactMaxKind {
    fn pack(range: BoundRange, max: f32, size: f32) -> Option<(Self, f32)> {
        if range == BoundRange::from(size) {
            Some((Self::FromSize, 0.0))
        } else if range == BoundRange::exactly(max) {
            Some((Self::ExactMax, 0.0))
        } else if range.high.is_infinite() && range.high.is_sign_positive() {
            Some((Self::FromVal, range.low))
        } else if range.low.to_bits() == size.to_bits() {
            Some((Self::SizeToVal, range.high))
        } else if range.low.to_bits() == range.high.to_bits() {
            Some((Self::ExactVal, range.low))
        } else {
            None
        }
    }

    fn from_bits(bits: u8) -> Self {
        match bits {
            0 => Self::FromSize,
            1 => Self::FromVal,
            2 => Self::SizeToVal,
            3 => Self::ExactVal,
            _ => Self::ExactMax,
        }
    }

    fn unpack(self, max: f32, size: f32, val: f32) -> BoundRange {
        match self {
            Self::FromSize => BoundRange::from(size),
            Self::FromVal => BoundRange::from(val),
            Self::SizeToVal => BoundRange {
                low: size,
                high: val,
            },
            Self::ExactVal => BoundRange::exactly(val),
            Self::ExactMax => BoundRange::exactly(max),
        }
    }
}

// One axis encoded with at most one extra `f32`: either a 0-float `min` with a
// 0-or-1-float `max`, or a 1-float `min` (`up_to(v)` / `exactly(v)`) with a
// 0-float `max` (`from(size)` / `exactly(max)`).
const MIN_UP_TO_VAL_FROM_SIZE: u8 = 20;
const MIN_UP_TO_VAL_EXACT_MAX: u8 = 21;
const MIN_EXACT_VAL_FROM_SIZE: u8 = 22;
const MIN_EXACT_VAL_EXACT_MAX: u8 = 23;

#[derive(Clone, Copy)]
struct CompactAxisSpec {
    kind: u8,
    val: f32,
}

impl CompactAxisSpec {
    fn pack(axis: AxisHold, min: f32, max: f32, size: f32) -> Option<Self> {
        if let Some(min_kind) = CompactMin::pack(axis.min, min, size)
            && let Some((max_kind, val)) = CompactMaxKind::pack(axis.max, max, size)
        {
            return Some(Self {
                kind: (min_kind as u8) | ((max_kind as u8) << 2),
                val,
            });
        }
        let max_is_from_size = axis.max == BoundRange::from(size);
        let max_is_exact_max = !max_is_from_size && axis.max == BoundRange::exactly(max);
        if !max_is_from_size && !max_is_exact_max {
            return None;
        }
        if axis.min.low.is_infinite() && axis.min.low.is_sign_negative() {
            let kind = if max_is_from_size {
                MIN_UP_TO_VAL_FROM_SIZE
            } else {
                MIN_UP_TO_VAL_EXACT_MAX
            };
            return Some(Self {
                kind,
                val: axis.min.high,
            });
        }
        if axis.min.low.to_bits() == axis.min.high.to_bits() {
            let kind = if max_is_from_size {
                MIN_EXACT_VAL_FROM_SIZE
            } else {
                MIN_EXACT_VAL_EXACT_MAX
            };
            return Some(Self {
                kind,
                val: axis.min.low,
            });
        }
        None
    }

    fn is_zero_float(self) -> bool {
        self.kind < MIN_UP_TO_VAL_FROM_SIZE
            && matches!(
                CompactMaxKind::from_bits((self.kind >> 2) & 7),
                CompactMaxKind::FromSize | CompactMaxKind::ExactMax
            )
    }

    fn unpack(self, min: f32, max: f32, size: f32) -> AxisHold {
        match self.kind {
            MIN_UP_TO_VAL_FROM_SIZE => AxisHold {
                min: BoundRange::up_to(self.val),
                max: BoundRange::from(size),
            },
            MIN_UP_TO_VAL_EXACT_MAX => AxisHold {
                min: BoundRange::up_to(self.val),
                max: BoundRange::exactly(max),
            },
            MIN_EXACT_VAL_FROM_SIZE => AxisHold {
                min: BoundRange::exactly(self.val),
                max: BoundRange::from(size),
            },
            MIN_EXACT_VAL_EXACT_MAX => AxisHold {
                min: BoundRange::exactly(self.val),
                max: BoundRange::exactly(max),
            },
            kind => {
                let min_kind = CompactMin::from_bits(kind & 3);
                let max_kind = CompactMaxKind::from_bits((kind >> 2) & 7);
                AxisHold {
                    min: min_kind.unpack(min, size),
                    max: max_kind.unpack(max, size, self.val),
                }
            }
        }
    }
}

// Compact encoding of `Option<ConstraintsHold>` relative to `constraints` and
// `measured.size`. Common axis holds fit inline in 16 B with zero allocation.
#[derive(Default)]
enum CompactHold {
    #[default]
    None,
    Compact {
        width_kind: u8,
        height_kind: u8,
        width_val: f32,
        height_val: f32,
    },
    BoundedWidth {
        min: CompactMin,
        height_kind: u8,
        max: BoundRange,
        height_val: f32,
    },
    // Padded wrapped text: `width.min = up_to(min_high)` + arbitrary `width.max`
    // + 0-float `height`.
    PaddedWidth {
        height_kind: u8,
        min_high: f32,
        max: BoundRange,
    },
    BoundedHeight {
        width_kind: u8,
        min: CompactMin,
        width_val: f32,
        max: BoundRange,
    },
    General(Box<ConstraintsHold>),
}

const _: () = assert!(
    size_of::<CompactHold>() <= 16,
    "CompactHold stays at most 16 B"
);

impl CompactHold {
    fn pack(
        hold: Option<ConstraintsHold>,
        constraints: Constraints,
        measured: MeasuredNode,
        reuse: Option<Box<ConstraintsHold>>,
    ) -> Self {
        let Some(hold) = hold else {
            return Self::None;
        };
        let size = measured.size();
        let width_spec = CompactAxisSpec::pack(
            hold.width,
            constraints.min_width,
            constraints.max_width,
            size.width,
        );
        let height_spec = CompactAxisSpec::pack(
            hold.height,
            constraints.min_height,
            constraints.max_height,
            size.height,
        );
        if let (Some(w), Some(h)) = (width_spec, height_spec) {
            return Self::Compact {
                width_kind: w.kind,
                height_kind: h.kind,
                width_val: w.val,
                height_val: h.val,
            };
        }
        if let Some(h) = height_spec {
            if let Some(min) = CompactMin::pack(hold.width.min, constraints.min_width, size.width) {
                return Self::BoundedWidth {
                    min,
                    height_kind: h.kind,
                    max: hold.width.max,
                    height_val: h.val,
                };
            }
            if h.is_zero_float()
                && hold.width.min.low.is_infinite()
                && hold.width.min.low.is_sign_negative()
            {
                return Self::PaddedWidth {
                    height_kind: h.kind,
                    min_high: hold.width.min.high,
                    max: hold.width.max,
                };
            }
        }
        if let Some(w) = width_spec
            && let Some(min) =
                CompactMin::pack(hold.height.min, constraints.min_height, size.height)
        {
            return Self::BoundedHeight {
                width_kind: w.kind,
                min,
                width_val: w.val,
                max: hold.height.max,
            };
        }
        let mut slot = reuse.unwrap_or_else(|| Box::new(hold));
        *slot = hold;
        Self::General(slot)
    }

    fn take_box(&mut self) -> Option<Box<ConstraintsHold>> {
        match std::mem::take(self) {
            Self::General(slot) => Some(slot),
            _ => None,
        }
    }

    fn unpack(&self, constraints: Constraints, measured: MeasuredNode) -> Option<ConstraintsHold> {
        let size = measured.size();
        match *self {
            Self::None => None,
            Self::Compact {
                width_kind,
                height_kind,
                width_val,
                height_val,
            } => Some(ConstraintsHold {
                width: CompactAxisSpec {
                    kind: width_kind,
                    val: width_val,
                }
                .unpack(constraints.min_width, constraints.max_width, size.width),
                height: CompactAxisSpec {
                    kind: height_kind,
                    val: height_val,
                }
                .unpack(
                    constraints.min_height,
                    constraints.max_height,
                    size.height,
                ),
            }),
            Self::BoundedWidth {
                min,
                height_kind,
                max,
                height_val,
            } => Some(ConstraintsHold {
                width: AxisHold {
                    min: min.unpack(constraints.min_width, size.width),
                    max,
                },
                height: CompactAxisSpec {
                    kind: height_kind,
                    val: height_val,
                }
                .unpack(
                    constraints.min_height,
                    constraints.max_height,
                    size.height,
                ),
            }),
            Self::PaddedWidth {
                height_kind,
                min_high,
                max,
            } => Some(ConstraintsHold {
                width: AxisHold {
                    min: BoundRange::up_to(min_high),
                    max,
                },
                height: CompactAxisSpec {
                    kind: height_kind,
                    val: 0.0,
                }
                .unpack(
                    constraints.min_height,
                    constraints.max_height,
                    size.height,
                ),
            }),
            Self::BoundedHeight {
                width_kind,
                min,
                width_val,
                max,
            } => Some(ConstraintsHold {
                width: CompactAxisSpec {
                    kind: width_kind,
                    val: width_val,
                }
                .unpack(constraints.min_width, constraints.max_width, size.width),
                height: AxisHold {
                    min: min.unpack(constraints.min_height, size.height),
                    max,
                },
            }),
            Self::General(ref hold) => Some(**hold),
        }
    }
}

use super::compact_measured::CompactMeasured;

struct MeasurementCacheEntry {
    constraints: Constraints,
    measured: CompactMeasured,
    // The other incoming constraints the measurement holds for.
    hold: CompactHold,
}

const _: () = assert!(
    size_of::<MeasurementCacheEntry>() <= 56,
    "MeasurementCacheEntry stays at most 56 B"
);

enum CachedMeasurement {
    Empty {
        hold_box: Option<Box<ConstraintsHold>>,
        measured_box: Option<Box<MeasuredNode>>,
    },
    Valid(MeasurementCacheEntry),
    // The measurement the cache last let go of. It is never served for a
    // measure; it still says how the node last measured and preserves any
    // boxed hold allocation for the next measure.
    Retired {
        measured: CompactMeasured,
        hold_box: Option<Box<ConstraintsHold>>,
    },
}

impl Default for CachedMeasurement {
    fn default() -> Self {
        Self::Empty {
            hold_box: None,
            measured_box: None,
        }
    }
}

impl CachedMeasurement {
    fn take_boxes(&mut self) -> (Option<Box<ConstraintsHold>>, Option<Box<MeasuredNode>>) {
        match std::mem::take(self) {
            Self::Empty {
                hold_box,
                measured_box,
            } => (hold_box, measured_box),
            Self::Valid(mut entry) => (entry.hold.take_box(), entry.measured.take_box()),
            Self::Retired { measured, hold_box } => (hold_box, measured.take_box()),
        }
    }
}

/// Selects which intrinsic size of a node to query, together with the size on the other axis.
#[derive(Clone, Copy, Debug)]
pub enum IntrinsicKind {
    /// Minimum intrinsic width for the given height, in logical pixels.
    MinWidth(f32),
    /// Maximum intrinsic width for the given height, in logical pixels.
    MaxWidth(f32),
    /// Minimum intrinsic height for the given width, in logical pixels.
    MinHeight(f32),
    /// Maximum intrinsic height for the given width, in logical pixels.
    MaxHeight(f32),
}

impl IntrinsicKind {
    fn discriminant(&self) -> u8 {
        match self {
            Self::MinWidth(_) => 0,
            Self::MaxWidth(_) => 1,
            Self::MinHeight(_) => 2,
            Self::MaxHeight(_) => 3,
        }
    }

    fn value_bits(&self) -> u32 {
        match self {
            Self::MinWidth(value)
            | Self::MaxWidth(value)
            | Self::MinHeight(value)
            | Self::MaxHeight(value) => value.to_bits(),
        }
    }
}

impl PartialEq for IntrinsicKind {
    fn eq(&self, other: &Self) -> bool {
        self.discriminant() == other.discriminant() && self.value_bits() == other.value_bits()
    }
}

impl Eq for IntrinsicKind {}

impl Hash for IntrinsicKind {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.discriminant().hash(state);
        self.value_bits().hash(state);
    }
}

#[derive(Default)]
struct NodeCacheState {
    epoch: PackedU64,
    measurement: CachedMeasurement,
    // The intrinsic sizes a parent read, `None` until one reads any: most
    // nodes never answer one.
    #[expect(
        clippy::box_collection,
        reason = "one word in every cache, where a vector takes three"
    )]
    intrinsics: Option<Box<Vec<(IntrinsicKind, f32)>>>,
}

const _: () = assert!(
    size_of::<NodeCacheState>() <= 72,
    "NodeCacheState stays at most 72 B"
);

impl NodeCacheState {
    fn clear_intrinsics(&mut self) {
        if let Some(intrinsics) = self.intrinsics.as_deref_mut() {
            intrinsics.clear();
        }
    }

    fn retire_measurement(&mut self) {
        if matches!(self.measurement, CachedMeasurement::Valid(_)) {
            let CachedMeasurement::Valid(mut entry) = std::mem::take(&mut self.measurement) else {
                return;
            };
            let hold_box = entry.hold.take_box();
            self.measurement = CachedMeasurement::Retired {
                measured: entry.measured,
                hold_box,
            };
        }
    }

    fn valid(&self) -> Option<&MeasurementCacheEntry> {
        match &self.measurement {
            CachedMeasurement::Valid(entry) => Some(entry),
            CachedMeasurement::Empty { .. } | CachedMeasurement::Retired { .. } => None,
        }
    }

    fn valid_mut(&mut self) -> Option<&mut MeasurementCacheEntry> {
        match &mut self.measurement {
            CachedMeasurement::Valid(entry) => Some(entry),
            CachedMeasurement::Empty { .. } | CachedMeasurement::Retired { .. } => None,
        }
    }
}

// What a node's layout shares with its parent's record of the node: the
// measurement cache and the node's dirty flags, which the parent's keep walk
// reads there without looking the node up.
const DIRT_MEASURE_BIT: u8 = 1 << 0;
const DIRT_LAYOUT_BIT: u8 = 1 << 1;
const DIRT_DESC_LAYOUT_BIT: u8 = 1 << 2;
const DIRT_DESC_MEASURE_BIT: u8 = 1 << 3;
const INTRINSICS_READ_BIT: u8 = 1 << 4;
const IGNORES_CHILD_SIZES_BIT: u8 = 1 << 5;
const DIRT_BITS_MASK: u8 =
    DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT | DIRT_DESC_LAYOUT_BIT | DIRT_DESC_MEASURE_BIT;

pub(crate) struct NodeCache {
    cache: RefCell<NodeCacheState>,
    // Bits 0..4: `LayoutDirt`, bit 4: `intrinsics_read`, bit 5: `ignores_child_sizes`.
    flags: Cell<u8>,
    // Counts the clears, which every change of the node's parent data runs,
    // and the node's drop, after which a recycled node may take its id with
    // other parts. A parent's record that saw the same count binds the node
    // again without looking it up.
    revision: Cell<u32>,
}

const _: () = assert!(size_of::<NodeCache>() <= 88, "NodeCache stays at most 88 B");

impl Default for NodeCache {
    fn default() -> Self {
        Self {
            cache: RefCell::default(),
            flags: Cell::new(DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT),
            revision: Cell::new(0),
        }
    }
}

impl NodeCache {
    #[inline]
    fn flag(&self, bit: u8) -> bool {
        (self.flags.get() & bit) != 0
    }

    #[inline]
    fn set_flag(&self, bit: u8, value: bool) {
        let current = self.flags.get();
        self.flags
            .set(if value { current | bit } else { current & !bit });
    }

    /// The flags of the node whose cache this is: dirty for a node that
    /// keeps its flags elsewhere.
    #[inline]
    pub(crate) fn dirt(&self) -> LayoutDirt {
        let bits = self.flags.get();
        LayoutDirt {
            measure: (bits & DIRT_MEASURE_BIT) != 0,
            layout: (bits & DIRT_LAYOUT_BIT) != 0,
            descendant: DescendantDirt {
                layout: (bits & DIRT_DESC_LAYOUT_BIT) != 0,
                measure: (bits & DIRT_DESC_MEASURE_BIT) != 0,
            },
        }
    }

    #[inline]
    pub(super) fn set_dirt(&self, dirt: LayoutDirt) {
        let mut bits = self.flags.get() & !DIRT_BITS_MASK;
        if dirt.measure {
            bits |= DIRT_MEASURE_BIT;
        }
        if dirt.layout {
            bits |= DIRT_LAYOUT_BIT;
        }
        if dirt.descendant.layout {
            bits |= DIRT_DESC_LAYOUT_BIT;
        }
        if dirt.descendant.measure {
            bits |= DIRT_DESC_MEASURE_BIT;
        }
        self.flags.set(bits);
    }

    fn update_dirt(&self, update: impl FnOnce(LayoutDirt) -> LayoutDirt) {
        self.set_dirt(update(self.dirt()));
    }

    // Marks the node as needing measure, and so layout.
    pub(crate) fn mark_needs_measure(&self) {
        self.update_dirt(|dirt| LayoutDirt {
            measure: true,
            layout: true,
            ..dirt
        });
    }

    // Marks the node as needing layout, not necessarily measure.
    pub(crate) fn mark_needs_layout(&self) {
        self.update_dirt(|dirt| LayoutDirt {
            layout: true,
            ..dirt
        });
    }

    pub(crate) fn clear_needs_measure(&self) {
        self.update_dirt(|dirt| LayoutDirt {
            measure: false,
            ..dirt
        });
    }

    // Marks a node below this one as needing layout, and measure when
    // `measure`, which also drops the intrinsic sizes.
    pub(crate) fn mark_descendant_needs_layout(&self, measure: bool) {
        self.update_dirt(|dirt| LayoutDirt {
            descendant: dirt.descendant.marked(measure),
            ..dirt
        });
        if measure {
            self.forget_intrinsics();
        }
    }

    /// Clears the node's layout flag and its descendants' flags, and returns
    /// the flags as they were, which [`Self::restore_dirt`] puts back.
    pub(crate) fn take_layout_dirt(&self) -> LayoutDirt {
        let dirt = self.dirt();
        self.clear_layout_dirt();
        dirt
    }

    /// Puts back flags [`Self::take_layout_dirt`] took.
    pub(crate) fn restore_dirt(&self, dirt: LayoutDirt) {
        self.set_dirt(dirt);
    }

    /// Clears the node's layout flag and its descendants' flags: the pass
    /// laid it out.
    pub(crate) fn clear_layout_dirt(&self) {
        self.set_dirt(LayoutDirt {
            layout: false,
            descendant: DescendantDirt::default(),
            ..self.dirt()
        });
    }

    pub(crate) fn clear(&self) {
        self.advance_revision();
        self.set_flag(INTRINSICS_READ_BIT | IGNORES_CHILD_SIZES_BIT, false);
        let mut state = self.cache.borrow_mut();
        state.retire_measurement();
        state.clear_intrinsics();
        state.epoch = PackedU64::default();
    }

    // Makes the cache that of a node not measured yet; the intrinsic sizes
    // keep their room, and the revision counts on.
    pub(crate) fn start_over(&self) {
        {
            let mut state = self.cache.borrow_mut();
            state.clear_intrinsics();
            let NodeCacheState {
                epoch,
                measurement,
                intrinsics: _,
            } = &mut *state;
            *epoch = PackedU64::default();
            let (hold_box, measured_box) = measurement.take_boxes();
            *measurement = CachedMeasurement::Empty {
                hold_box,
                measured_box,
            };
        }
        self.flags.set(DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT);
    }

    pub(crate) fn revision(&self) -> u32 {
        self.revision.get()
    }

    pub(crate) fn advance_revision(&self) {
        self.revision.set(self.revision.get().wrapping_add(1));
    }

    pub(crate) fn activate(&self, epoch: u64) {
        let mut state = self.cache.borrow_mut();
        if state.epoch.get() != epoch {
            state.retire_measurement();
            state.clear_intrinsics();
            self.set_flag(INTRINSICS_READ_BIT, false);
            state.epoch = PackedU64::new(epoch);
        }
    }

    // The node's last measurement, whatever constraints it was made under:
    // the one the cache holds, or else the one it last let go of.
    pub(crate) fn held_measurement(&self) -> Option<MeasuredNode> {
        match &self.cache.borrow().measurement {
            CachedMeasurement::Valid(entry) => Some(entry.measured.unpack()),
            CachedMeasurement::Retired { measured, .. } => Some(measured.unpack()),
            CachedMeasurement::Empty { .. } => None,
        }
    }

    // Lets go of the measurement the cache holds, for a measure of the node
    // that replaces it.
    pub(crate) fn clear_measurement(&self) {
        self.set_flag(IGNORES_CHILD_SIZES_BIT, false);
        let mut state = self.cache.borrow_mut();
        let (hold_box, measured_box) = state.measurement.take_boxes();
        state.measurement = CachedMeasurement::Empty {
            hold_box,
            measured_box,
        };
    }

    /// Drops the intrinsic sizes, which depend on every node below: one of
    /// them changed. A parent's earlier read still counts for
    /// [`Self::has_intrinsics`].
    pub(crate) fn forget_intrinsics(&self) {
        self.cache.borrow_mut().clear_intrinsics();
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.cache.borrow().epoch.get()
    }

    // The measurement the cache holds for `constraints`: one made under
    // them, or one whose hold contains them. A caller asks only while the
    // node and everything below it are clean.
    pub(crate) fn get_measurement(&self, constraints: Constraints) -> Option<MeasuredNode> {
        let state = self.cache.borrow();
        let entry = state.valid()?;
        let measured = entry.measured.unpack();
        if entry.constraints == constraints
            || entry
                .hold
                .unpack(entry.constraints, measured)
                .is_some_and(|hold| hold.contains(constraints))
        {
            Some(measured)
        } else {
            None
        }
    }

    // The constraints of the measurement the cache holds.
    pub(crate) fn measured_constraints(&self) -> Option<Constraints> {
        self.cache.borrow().valid().map(|entry| entry.constraints)
    }

    // Whether a parent read intrinsic sizes from this cache.
    #[inline]
    pub(crate) fn has_intrinsics(&self) -> bool {
        self.flag(INTRINSICS_READ_BIT)
    }

    // The measurement the cache holds, with the other constraints it holds
    // for.
    pub(crate) fn held_with_hold(&self) -> Option<(MeasuredNode, ConstraintsHold)> {
        let state = self.cache.borrow();
        let entry = state.valid()?;
        let measured = entry.measured.unpack();
        let hold = entry.hold.unpack(entry.constraints, measured)?;
        Some((measured, hold))
    }

    // Stores `measured` for `constraints`. When the cache holds the same
    // measurement, its hold stays with it, as does whether it ignores its
    // children's sizes.
    pub(crate) fn store_measurement(&self, constraints: Constraints, measured: MeasuredNode) {
        let mut state = self.cache.borrow_mut();
        if let Some(entry) = state.valid_mut()
            && entry.measured.unpack() == measured
        {
            if entry.constraints != constraints {
                let hold = entry.hold.unpack(entry.constraints, measured);
                let reuse = entry.hold.take_box();
                entry.constraints = constraints;
                entry.hold = CompactHold::pack(hold, constraints, measured, reuse);
            }
            return;
        }
        let (_, measured_box) = state.measurement.take_boxes();
        self.set_flag(IGNORES_CHILD_SIZES_BIT, false);
        state.measurement = CachedMeasurement::Valid(MeasurementCacheEntry {
            constraints,
            measured: CompactMeasured::pack(measured, measured_box),
            hold: CompactHold::None,
        });
    }

    // Keeps the measurement the cache holds, with its hold, for
    // `constraints`: a walk over its children found it the same.
    pub(crate) fn store_kept_measurement(&self, constraints: Constraints) {
        if let Some(entry) = self.cache.borrow_mut().valid_mut()
            && entry.constraints != constraints
        {
            let measured = entry.measured.unpack();
            let hold = entry.hold.unpack(entry.constraints, measured);
            let reuse = entry.hold.take_box();
            entry.constraints = constraints;
            entry.hold = CompactHold::pack(hold, constraints, measured, reuse);
        }
    }

    // Stores `measured` for `constraints` and the other constraints `hold`
    // says it holds for.
    pub(crate) fn store_held_measurement(
        &self,
        constraints: Constraints,
        measured: MeasuredNode,
        hold: Option<ConstraintsHold>,
        ignores_child_sizes: bool,
    ) {
        let mut state = self.cache.borrow_mut();
        let (hold_box, measured_box) = state.measurement.take_boxes();
        self.set_flag(IGNORES_CHILD_SIZES_BIT, ignores_child_sizes);
        state.measurement = CachedMeasurement::Valid(MeasurementCacheEntry {
            constraints,
            measured: CompactMeasured::pack(measured, measured_box),
            hold: CompactHold::pack(hold, constraints, measured, hold_box),
        });
    }

    // Stores `measured`, a measurement the cache has, for `constraints`
    // alone: a child of it measured to another size, which the other
    // constraints its hold names may not take.
    pub(crate) fn store_resized_measurement(
        &self,
        constraints: Constraints,
        measured: MeasuredNode,
    ) {
        self.store_held_measurement(constraints, measured, None, true);
    }

    // Runs `read` on the measurement the cache holds, with whether it
    // ignores its children's sizes; `None` while it holds none.
    pub(crate) fn read_measurement<R>(
        &self,
        read: impl FnOnce(&MeasuredNode, bool) -> R,
    ) -> Option<R> {
        let state = self.cache.borrow();
        state.valid().map(|entry| {
            let measured = entry.measured.unpack();
            read(&measured, self.flag(IGNORES_CHILD_SIZES_BIT))
        })
    }

    // Whether the measurement the cache holds ignores its children's sizes.
    #[inline]
    pub(crate) fn ignores_child_sizes(&self) -> bool {
        self.flag(IGNORES_CHILD_SIZES_BIT)
    }

    pub(crate) fn get_intrinsic(&self, kind: &IntrinsicKind) -> Option<f32> {
        let state = self.cache.borrow();
        state
            .intrinsics
            .as_deref()?
            .iter()
            .find(|(stored_kind, _)| stored_kind == kind)
            .map(|(_, value)| *value)
    }

    pub(crate) fn store_intrinsic(&self, kind: IntrinsicKind, value: f32) {
        self.set_flag(INTRINSICS_READ_BIT, true);
        let mut state = self.cache.borrow_mut();
        let intrinsics = state.intrinsics.get_or_insert_default();
        if let Some((_, existing)) = intrinsics
            .iter_mut()
            .find(|(stored_kind, _)| stored_kind == &kind)
        {
            *existing = value;
        } else {
            intrinsics.push((kind, value));
        }
    }
}
