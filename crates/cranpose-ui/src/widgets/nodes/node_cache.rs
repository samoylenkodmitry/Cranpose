//! The measurement cache of a layout node and its dirty flags.

use std::cell::Cell;

use cranpose_ui_layout::{AxisHold, BoundRange, Constraints, ConstraintsHold};

use super::layout_dirt::{DescendantDirt, LayoutDirt};
use crate::layout::MeasuredNode;

// One axis `min` bound encoded relative to incoming `min` constraint and `size`.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum CompactMin {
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
pub(super) enum CompactHold {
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
    pub(super) fn pack(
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

    pub(super) fn take_box(&mut self) -> Option<Box<ConstraintsHold>> {
        match std::mem::take(self) {
            Self::General(slot) => Some(slot),
            _ => None,
        }
    }

    pub(super) fn unpack(
        &self,
        constraints: Constraints,
        measured: MeasuredNode,
    ) -> Option<ConstraintsHold> {
        self.unpack_for_size(constraints, measured.size())
    }

    pub(super) fn unpack_for_size(
        &self,
        constraints: Constraints,
        size: crate::modifier::Size,
    ) -> Option<ConstraintsHold> {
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

    // Whether the hold, read against `constraints` and `size`, contains
    // `query`, as `ConstraintsHold::contains` tells: the height decodes only
    // when the width holds.
    #[inline]
    pub(super) fn contains(
        &self,
        constraints: Constraints,
        size: crate::modifier::Size,
        query: Constraints,
    ) -> bool {
        self.width(constraints, size.width)
            .is_some_and(|width| width.contains(query.min_width, query.max_width))
            && self
                .height(constraints, size.height)
                .is_some_and(|height| height.contains(query.min_height, query.max_height))
    }

    // The axes one at a time, for `contains`. `unpack_for_size` keeps one
    // match for both: these two in its place cost 4 instructions a node at
    // the start of the still wall.
    #[inline]
    fn width(&self, constraints: Constraints, size: f32) -> Option<AxisHold> {
        match *self {
            Self::None => None,
            Self::Compact {
                width_kind,
                width_val,
                ..
            }
            | Self::BoundedHeight {
                width_kind,
                width_val,
                ..
            } => Some(
                CompactAxisSpec {
                    kind: width_kind,
                    val: width_val,
                }
                .unpack(constraints.min_width, constraints.max_width, size),
            ),
            Self::BoundedWidth { min, max, .. } => Some(AxisHold {
                min: min.unpack(constraints.min_width, size),
                max,
            }),
            Self::PaddedWidth { min_high, max, .. } => Some(AxisHold {
                min: BoundRange::up_to(min_high),
                max,
            }),
            Self::General(ref hold) => Some(hold.width),
        }
    }

    #[inline]
    fn height(&self, constraints: Constraints, size: f32) -> Option<AxisHold> {
        let (kind, val) = match *self {
            Self::None => return None,
            Self::Compact {
                height_kind,
                height_val,
                ..
            }
            | Self::BoundedWidth {
                height_kind,
                height_val,
                ..
            } => (height_kind, height_val),
            Self::PaddedWidth { height_kind, .. } => (height_kind, 0.0),
            Self::BoundedHeight { min, max, .. } => {
                return Some(AxisHold {
                    min: min.unpack(constraints.min_height, size),
                    max,
                });
            }
            Self::General(ref hold) => return Some(hold.height),
        };
        Some(CompactAxisSpec { kind, val }.unpack(
            constraints.min_height,
            constraints.max_height,
            size,
        ))
    }
}

use super::{
    cached_measurement::{CachedMeasurement, KeyMatch},
    intrinsic_kind::IntrinsicKind,
};

// What a node's layout shares with its parent's record of the node: the
// measurement cache and the node's dirty flags, which the parent's keep walk
// reads there without looking the node up.
const DIRT_MEASURE_BIT: u8 = 1 << 0;
const DIRT_LAYOUT_BIT: u8 = 1 << 1;
const DIRT_DESC_LAYOUT_BIT: u8 = 1 << 2;
const DIRT_DESC_MEASURE_BIT: u8 = 1 << 3;
const INTRINSICS_READ_BIT: u8 = 1 << 4;
const IGNORES_CHILD_SIZES_BIT: u8 = 1 << 5;
// Clear while `cache` holds no measurement to serve; a measurement the cache
// let go of stays there for `held_measurement` alone.
const HAS_MEASUREMENT_BIT: u8 = 1 << 6;
const PLAIN_EMPTY_BIT: u8 = 1 << 7;
const DIRT_BITS_MASK: u8 =
    DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT | DIRT_DESC_LAYOUT_BIT | DIRT_DESC_MEASURE_BIT;
const REVISION_MASK: u32 = (1 << 20) - 1;
const HAS_NONZERO_OFFSET_BIT: u32 = 1 << 22;
const HAS_ALIGNMENT_LINES_BIT: u32 = 1 << 23;
const FLAGS_SHIFT: u32 = 24;
const NON_FLAGS_MASK: u32 = (1 << FLAGS_SHIFT) - 1;

pub(crate) struct NodeCache {
    cache: Cell<CachedMeasurement>,
    // Bits 0..20: `revision` (counts clears and drops so a parent's record
    // detects recycled parts); bits 22..24: cached offset/baseline flags;
    // bits 24..32: `LayoutDirt`, intrinsic/ignore, and cache occupancy flags.
    revision_and_flags: Cell<u32>,
    epoch: Cell<u32>,
}

const _: () = assert!(size_of::<NodeCache>() <= 40, "NodeCache stays at most 40 B");

impl Default for NodeCache {
    fn default() -> Self {
        Self {
            cache: Cell::default(),
            revision_and_flags: Cell::new(
                u32::from(DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT | PLAIN_EMPTY_BIT) << FLAGS_SHIFT,
            ),
            epoch: Cell::new(0),
        }
    }
}

impl NodeCache {
    #[inline]
    fn flags_byte(&self) -> u8 {
        (self.revision_and_flags.get() >> FLAGS_SHIFT) as u8
    }

    #[inline]
    fn set_flags_byte(&self, flags: u8) {
        let low = self.revision_and_flags.get() & NON_FLAGS_MASK;
        self.revision_and_flags
            .set(low | (u32::from(flags) << FLAGS_SHIFT));
    }

    #[inline]
    fn update_bits(&self, clear: u32, set: u32) {
        self.revision_and_flags
            .set((self.revision_and_flags.get() & !clear) | set);
    }

    #[inline]
    fn apply_stored_bits(&self, measured: &MeasuredNode, ignores_child_sizes: bool) {
        let clear = HAS_NONZERO_OFFSET_BIT
            | HAS_ALIGNMENT_LINES_BIT
            | (u32::from(PLAIN_EMPTY_BIT | IGNORES_CHILD_SIZES_BIT) << FLAGS_SHIFT);
        let flags = HAS_MEASUREMENT_BIT
            | if ignores_child_sizes {
                IGNORES_CHILD_SIZES_BIT
            } else {
                0
            };
        let offset_bit = if measured.offset.x.to_bits() != 0 || measured.offset.y.to_bits() != 0 {
            HAS_NONZERO_OFFSET_BIT
        } else {
            0
        };
        let lines_bit = if measured.alignment_lines.first_baseline().is_some()
            || measured.alignment_lines.last_baseline().is_some()
        {
            HAS_ALIGNMENT_LINES_BIT
        } else {
            0
        };
        self.update_bits(
            clear,
            (u32::from(flags) << FLAGS_SHIFT) | offset_bit | lines_bit,
        );
    }

    #[inline]
    fn flag(&self, bit: u8) -> bool {
        (self.flags_byte() & bit) != 0
    }

    #[inline]
    fn set_flag(&self, bit: u8, value: bool) {
        let current = self.flags_byte();
        self.set_flags_byte(if value { current | bit } else { current & !bit });
    }

    /// The flags of the node whose cache this is: dirty for a node that
    /// keeps its flags elsewhere.
    #[inline]
    pub(crate) fn dirt(&self) -> LayoutDirt {
        let bits = self.flags_byte();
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
        let mut bits = self.flags_byte() & !DIRT_BITS_MASK;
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
        self.set_flags_byte(bits);
    }

    #[inline]
    pub(crate) fn mark_needs_measure(&self) {
        self.update_bits(
            0,
            u32::from(DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT) << FLAGS_SHIFT,
        );
    }

    #[inline]
    pub(crate) fn mark_needs_layout(&self) {
        self.update_bits(0, u32::from(DIRT_LAYOUT_BIT) << FLAGS_SHIFT);
    }

    #[inline]
    pub(crate) fn clear_needs_measure(&self) {
        self.update_bits(u32::from(DIRT_MEASURE_BIT) << FLAGS_SHIFT, 0);
    }

    pub(crate) fn mark_descendant_needs_layout(&self, measure: bool) {
        let bits = DIRT_DESC_LAYOUT_BIT | if measure { DIRT_DESC_MEASURE_BIT } else { 0 };
        self.update_bits(0, u32::from(bits) << FLAGS_SHIFT);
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
    #[inline]
    pub(crate) fn clear_layout_dirt(&self) {
        let mask = u32::from(DIRT_LAYOUT_BIT | DIRT_DESC_LAYOUT_BIT | DIRT_DESC_MEASURE_BIT);
        self.update_bits(mask << FLAGS_SHIFT, 0);
    }

    #[inline]
    pub(crate) fn clear_measure_and_layout_dirt(&self) {
        self.update_bits(u32::from(DIRT_BITS_MASK) << FLAGS_SHIFT, 0);
    }

    #[inline]
    fn with_cache<R>(&self, f: impl FnOnce(&CachedMeasurement) -> R) -> R {
        let cache = self.cache.take();
        let result = f(&cache);
        // `self.cache` holds default `Empty` (no heap ownership); forgetting it
        // avoids invoking `drop_in_place::<CachedMeasurement>` on every read.
        std::mem::forget(self.cache.replace(cache));
        result
    }

    #[inline]
    fn with_cache_mut<R>(&self, f: impl FnOnce(&mut CachedMeasurement) -> R) -> R {
        let mut cache = self.cache.take();
        let result = f(&mut cache);
        // `self.cache` holds default `Empty` (no heap ownership); forgetting it
        // avoids invoking `drop_in_place::<CachedMeasurement>` on every update.
        std::mem::forget(self.cache.replace(cache));
        result
    }

    #[inline]
    fn apply_retired_bits(&self, extra_clear: u8, plain_empty: bool) {
        let clear = HAS_ALIGNMENT_LINES_BIT
            | (u32::from(HAS_MEASUREMENT_BIT | extra_clear) << FLAGS_SHIFT)
            | if plain_empty {
                HAS_NONZERO_OFFSET_BIT
            } else {
                0
            };
        let set = if plain_empty {
            u32::from(PLAIN_EMPTY_BIT) << FLAGS_SHIFT
        } else {
            0
        };
        self.update_bits(clear, set);
    }

    pub(crate) fn clear(&self) {
        self.advance_revision();
        self.epoch.set(0);
        if self.flag(PLAIN_EMPTY_BIT) {
            self.set_flag(INTRINSICS_READ_BIT | IGNORES_CHILD_SIZES_BIT, false);
            return;
        }
        let plain_empty = self.with_cache_mut(|cache| {
            cache.clear_intrinsics();
            cache.is_unboxed_empty()
        });
        self.apply_retired_bits(INTRINSICS_READ_BIT | IGNORES_CHILD_SIZES_BIT, plain_empty);
    }

    // Makes the cache that of a node not measured yet; the intrinsic sizes
    // keep their room, and the revision counts on.
    pub(crate) fn start_over(&self) {
        self.epoch.set(0);
        let plain_empty = if self.flag(PLAIN_EMPTY_BIT) {
            true
        } else {
            self.with_cache_mut(|cache| {
                cache.clear_intrinsics();
                let (hold_box, full_box) = cache.take_boxes();
                *cache.inner_mut() =
                    CachedMeasurement::empty_with(Constraints::tight(0.0, 0.0), hold_box, full_box);
                cache.is_unboxed_empty()
            })
        };
        let rev = self.revision_and_flags.get() & REVISION_MASK;
        let flags =
            DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT | if plain_empty { PLAIN_EMPTY_BIT } else { 0 };
        self.revision_and_flags
            .set(rev | (u32::from(flags) << FLAGS_SHIFT));
    }

    #[inline]
    pub(crate) fn revision(&self) -> u32 {
        self.revision_and_flags.get() & REVISION_MASK
    }

    #[inline]
    pub(crate) fn advance_revision(&self) {
        let packed = self.revision_and_flags.get();
        let next_rev = (packed.wrapping_add(1)) & REVISION_MASK;
        self.revision_and_flags
            .set((packed & !REVISION_MASK) | next_rev);
    }

    #[inline]
    pub(crate) fn activate(&self, epoch: u32) {
        if self.epoch.get() == epoch {
            return;
        }
        if self.flag(PLAIN_EMPTY_BIT) {
            self.epoch.set(epoch);
            return;
        }
        self.activate_cold(epoch);
    }

    // Reached with `PLAIN_EMPTY_BIT` clear. Every write that leaves the cache
    // an unboxed `Empty` sets that bit, so the cache here owns a box or holds
    // a measurement, and only its intrinsic sizes change.
    #[inline(never)]
    fn activate_cold(&self, epoch: u32) {
        let had_intrinsics = self.flag(INTRINSICS_READ_BIT);
        self.epoch.set(epoch);
        let extra = if had_intrinsics {
            self.with_cache_mut(CachedMeasurement::clear_intrinsics);
            INTRINSICS_READ_BIT
        } else {
            0
        };
        self.apply_retired_bits(extra, false);
    }

    // The node's last measurement, whatever constraints it was made under:
    // the one the cache holds, or else the one it last let go of.
    pub(crate) fn held_measurement(&self, size: crate::modifier::Size) -> Option<MeasuredNode> {
        if self.flag(PLAIN_EMPTY_BIT) {
            return None;
        }
        self.with_cache(|cache| cache.valid_measured(size))
    }

    #[inline]
    pub(crate) fn held_offset(&self) -> Option<crate::modifier::Point> {
        let packed = self.revision_and_flags.get();
        let flags = (packed >> FLAGS_SHIFT) as u8;
        if (flags & PLAIN_EMPTY_BIT) != 0 {
            return None;
        }
        if (flags & HAS_MEASUREMENT_BIT) != 0 && (packed & HAS_NONZERO_OFFSET_BIT) == 0 {
            return Some(crate::modifier::Point::default());
        }
        self.with_cache(CachedMeasurement::held_offset)
    }

    #[inline]
    pub(crate) fn held_alignment_lines(&self) -> Option<cranpose_ui_layout::AlignmentLines> {
        if (self.revision_and_flags.get() & HAS_ALIGNMENT_LINES_BIT) == 0 {
            return None;
        }
        self.with_cache(CachedMeasurement::held_alignment_lines)
    }

    #[inline]
    pub(crate) fn has_measurement(&self) -> bool {
        self.flag(HAS_MEASUREMENT_BIT)
    }

    #[inline]
    pub(crate) fn is_plain_empty(&self) -> bool {
        self.flag(PLAIN_EMPTY_BIT)
    }

    // Lets go of the measurement the cache holds, for a measure of the node
    // that replaces it. It stays there for `held_measurement` alone, as a
    // retired one does, until the measure's store packs over it.
    #[inline]
    pub(crate) fn clear_measurement(&self) {
        if self.flag(PLAIN_EMPTY_BIT) {
            return;
        }
        self.retire_measurement();
    }

    // Out of line: a node measured for the first time holds no measurement,
    // and its measure stays small.
    #[inline(never)]
    fn retire_measurement(&self) {
        self.apply_retired_bits(IGNORES_CHILD_SIZES_BIT, false);
    }

    // Drops the intrinsic sizes, which depend on every node below: one of
    // them changed. A parent's earlier read still counts for `has_intrinsics`.
    #[inline]
    pub(crate) fn forget_intrinsics(&self) {
        if self.flag(INTRINSICS_READ_BIT) {
            self.with_cache_mut(CachedMeasurement::clear_intrinsics);
        }
    }

    #[inline]
    pub(crate) fn epoch(&self) -> u32 {
        self.epoch.get()
    }

    // The measurement the cache holds for `constraints`: one made under
    // them, or one whose hold contains them. A caller asks only while the
    // node and everything below it are clean.
    #[inline]
    pub(crate) fn get_measurement(
        &self,
        constraints: Constraints,
        size: crate::modifier::Size,
    ) -> Option<MeasuredNode> {
        if !self.flag(HAS_MEASUREMENT_BIT) {
            return None;
        }
        self.with_cache(|cache| cache.matches_constraints(constraints, size))
    }

    // The measurement the cache holds for `constraints`, as `get_measurement`
    // finds it, kept for `constraints` as `store_kept_measurement` keeps it.
    #[inline]
    pub(crate) fn reuse_measurement(
        &self,
        constraints: Constraints,
        size: crate::modifier::Size,
    ) -> Option<MeasuredNode> {
        if !self.flag(HAS_MEASUREMENT_BIT) {
            return None;
        }
        let (measured, key) = self.with_cache(|cache| cache.match_query(constraints, size))?;
        if key == KeyMatch::Held {
            self.with_cache_mut(|cache| cache.move_key(constraints, size));
        }
        Some(measured)
    }

    // The constraints of the measurement the cache holds.
    #[inline]
    pub(crate) fn measured_constraints(&self) -> Option<Constraints> {
        if !self.flag(HAS_MEASUREMENT_BIT) {
            return None;
        }
        self.with_cache(CachedMeasurement::valid_constraints)
    }

    // The constraints last stored in the cache, even after retirement or clear.
    pub(crate) fn last_constraints(&self) -> Constraints {
        self.with_cache(CachedMeasurement::last_constraints)
    }

    // Whether a parent read intrinsic sizes from this cache.
    #[inline]
    pub(crate) fn has_intrinsics(&self) -> bool {
        self.flag(INTRINSICS_READ_BIT)
    }

    // The measurement the cache holds, with the other constraints it holds
    // for.
    #[inline]
    pub(crate) fn held_size_and_hold(
        &self,
        size: crate::modifier::Size,
    ) -> Option<(crate::modifier::Size, ConstraintsHold)> {
        if !self.flag(HAS_MEASUREMENT_BIT) {
            return None;
        }
        self.with_cache(|cache| cache.valid_size_and_hold(size))
    }

    // Stores `measured` for `constraints`. When the cache holds the same
    // measurement, its hold stays with it, as does whether it ignores its
    // children's sizes.
    pub(crate) fn store_measurement(
        &self,
        constraints: Constraints,
        measured: MeasuredNode,
        prev_size: crate::modifier::Size,
    ) {
        if self.flag(PLAIN_EMPTY_BIT) {
            let packed =
                CachedMeasurement::pack_valid(constraints, measured, CompactHold::None, None);
            // `PLAIN_EMPTY_BIT` guarantees unboxed `Empty` (no heap ownership).
            std::mem::forget(self.cache.replace(packed));
            self.apply_stored_bits(&measured, false);
            return;
        }
        let mut rekeyed = false;
        let valid = self.flag(HAS_MEASUREMENT_BIT);
        self.with_cache_mut(|cache| {
            if valid && cache.rekey_valid(constraints, Some(measured), prev_size) {
                rekeyed = true;
                return;
            }
            let (_, measured_box) = cache.take_boxes();
            *cache.inner_mut() = CachedMeasurement::pack_valid(
                constraints,
                measured,
                CompactHold::None,
                measured_box,
            );
        });
        if !rekeyed {
            self.apply_stored_bits(&measured, false);
        }
    }

    // Keeps the measurement the cache holds, with its hold, for
    // `constraints`: a walk over its children found it the same.
    pub(crate) fn store_kept_measurement(
        &self,
        constraints: Constraints,
        size: crate::modifier::Size,
    ) {
        if self.flag(HAS_MEASUREMENT_BIT) {
            self.with_cache_mut(|cache| {
                let _rekeyed = cache.rekey_valid(constraints, None, size);
            });
            return;
        }
        let plain_empty = self.with_cache_mut(|cache| {
            cache.set_empty_constraints(constraints);
            cache.is_unboxed_empty()
        });
        self.set_flag(PLAIN_EMPTY_BIT, plain_empty);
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
        if self.flag(PLAIN_EMPTY_BIT) {
            let packed = CachedMeasurement::pack_valid(
                constraints,
                measured,
                CompactHold::pack(hold, constraints, measured, None),
                None,
            );
            // `PLAIN_EMPTY_BIT` guarantees unboxed `Empty` (no heap ownership).
            std::mem::forget(self.cache.replace(packed));
            self.apply_stored_bits(&measured, ignores_child_sizes);
            return;
        }
        self.with_cache_mut(|cache| {
            let (hold_box, measured_box) = cache.take_boxes();
            *cache.inner_mut() = CachedMeasurement::pack_valid(
                constraints,
                measured,
                CompactHold::pack(hold, constraints, measured, hold_box),
                measured_box,
            );
        });
        self.apply_stored_bits(&measured, ignores_child_sizes);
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
        size: crate::modifier::Size,
        read: impl FnOnce(&MeasuredNode, bool) -> R,
    ) -> Option<R> {
        if !self.flag(HAS_MEASUREMENT_BIT) {
            return None;
        }
        let measured = self.with_cache(|cache| cache.valid_measured(size));
        measured.map(|measured| read(&measured, self.flag(IGNORES_CHILD_SIZES_BIT)))
    }

    // Whether the measurement the cache holds ignores its children's sizes.
    #[inline]
    pub(crate) fn ignores_child_sizes(&self) -> bool {
        self.flag(IGNORES_CHILD_SIZES_BIT)
    }

    #[inline]
    pub(crate) fn get_intrinsic(&self, kind: &IntrinsicKind) -> Option<f32> {
        if !self.flag(INTRINSICS_READ_BIT) {
            return None;
        }
        self.with_cache(|cache| cache.intrinsic(*kind))
    }

    pub(crate) fn store_intrinsic(&self, kind: IntrinsicKind, value: f32) {
        self.update_bits(
            u32::from(PLAIN_EMPTY_BIT) << FLAGS_SHIFT,
            u32::from(INTRINSICS_READ_BIT) << FLAGS_SHIFT,
        );
        self.with_cache_mut(|cache| cache.store_intrinsic(kind, value));
    }
}
