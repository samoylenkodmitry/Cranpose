//! The measurement cache of a layout node and its dirty flags.

use std::cell::Cell;

use cranpose_ui_layout::{AlignmentLines, Constraints, ConstraintsHold};

use super::{
    cached_measurement::{CachedMeasurement, KeyMatch},
    compact_hold::CompactHold,
    intrinsic_kind::IntrinsicKind,
    layout_dirt::{DescendantDirt, LayoutDirt},
};
use crate::layout::MeasuredNode;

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
const REVISION_MASK: u32 = (1 << 19) - 1;
// Set while the node gets other constraints than at its measure before: its
// hold is of use.
const CONSTRAINTS_MOVE_BIT: u32 = 1 << 19;
// Set while the hold of the measurement comes from the node's own modifiers:
// no change of a child changes it.
const HOLDS_ALONE_BIT: u32 = 1 << 20;
// Set by `watch_hold` and cleared by a store of another hold.
const HOLD_STAYS_BIT: u32 = 1 << 21;
const HAS_NONZERO_OFFSET_BIT: u32 = 1 << 22;
// Set from the first read of the node's baselines on: the measurement then
// holds those of the children too.
const HOLDS_ALL_LINES_BIT: u32 = 1 << 23;
const FLAGS_SHIFT: u32 = 24;
const NON_FLAGS_MASK: u32 = (1 << FLAGS_SHIFT) - 1;

// Whether a measurement holds for all the constraints for which it held when
// its parent began to watch it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum WatchedHold {
    Stays,
    #[default]
    Changed,
}

// What a node does with the hold that its children give it. While its
// constraints stay, nothing asks for the hold, and to keep it true would be
// work for nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HoldUse {
    None,
    Answers,
}

fn covers(hold: ConstraintsHold, other: ConstraintsHold) -> bool {
    hold == other || hold.intersect(other) == Some(other)
}

// The other constraints for which a measurement holds.
#[derive(Clone, Copy, Default)]
pub(crate) struct MeasuredHold {
    pub(crate) hold: Option<ConstraintsHold>,
    // It comes from the node's own modifiers and not from its children.
    pub(crate) alone: bool,
}

pub(crate) struct NodeCache {
    cache: Cell<CachedMeasurement>,
    // Bits 0..19: `revision` (counts clears and drops so a parent's record
    // detects recycled parts); bits 19..22: the hold's flags; bits 22..24:
    // whether the node has an offset and whether its baselines were read;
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
    fn apply_stored_bits(
        &self,
        measured: &MeasuredNode,
        ignores_child_sizes: bool,
        hold_bits: u32,
    ) {
        let clear = CONSTRAINTS_MOVE_BIT
            | HOLDS_ALONE_BIT
            | HOLD_STAYS_BIT
            | HAS_NONZERO_OFFSET_BIT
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
        self.update_bits(
            clear,
            (u32::from(flags) << FLAGS_SHIFT) | hold_bits | offset_bit,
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
        let clear = (u32::from(HAS_MEASUREMENT_BIT | extra_clear) << FLAGS_SHIFT)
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
                cache.repack(|hold_box, full_box| {
                    CachedMeasurement::empty_with(Constraints::tight(0.0, 0.0), hold_box, full_box)
                });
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

    // Activates a cache that holds a plain empty measurement, as `activate`
    // does: the epoch alone changes.
    #[inline]
    pub(crate) fn set_epoch(&self, epoch: u32) {
        self.epoch.set(epoch);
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

    // Begins to watch the hold of `held_measurement`, for `watched_hold`, when
    // the parent has use for it.
    #[inline]
    pub(crate) fn watch_hold(&self, parent: HoldUse) {
        let watched = match parent {
            HoldUse::None => 0,
            HoldUse::Answers => HOLD_STAYS_BIT,
        };
        self.update_bits(HOLD_STAYS_BIT, watched);
    }

    // What the node does with a hold that comes from its children.
    #[inline]
    pub(crate) fn hold_use(&self) -> HoldUse {
        let bits = self.revision_and_flags.get() & (CONSTRAINTS_MOVE_BIT | HOLDS_ALONE_BIT);
        if bits == CONSTRAINTS_MOVE_BIT {
            HoldUse::Answers
        } else {
            HoldUse::None
        }
    }

    // Whether the next measurement needs its hold, though the node changed:
    // its parent watches it, or its own constraints move.
    #[inline]
    pub(crate) fn needs_hold(&self) -> bool {
        (self.revision_and_flags.get() & (HOLD_STAYS_BIT | CONSTRAINTS_MOVE_BIT)) != 0
    }

    // What became of the hold since the last `watch_hold`.
    #[inline]
    pub(crate) fn watched_hold(&self) -> WatchedHold {
        if (self.revision_and_flags.get() & HOLD_STAYS_BIT) != 0 {
            WatchedHold::Stays
        } else {
            WatchedHold::Changed
        }
    }

    // Whether no change of a child changes the constraints for which the
    // measurement holds.
    #[inline]
    pub(crate) fn holds_alone(&self) -> bool {
        (self.revision_and_flags.get() & HOLDS_ALONE_BIT) != 0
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
    pub(crate) fn holds_all_lines(&self) -> bool {
        (self.revision_and_flags.get() & HOLDS_ALL_LINES_BIT) != 0
    }

    // Puts `lines`, the node's own baselines and those of its children, into
    // the measurement that the cache holds.
    pub(crate) fn hold_all_lines(&self, lines: AlignmentLines, size: crate::modifier::Size) {
        self.update_bits(0, HOLDS_ALL_LINES_BIT);
        self.with_cache_mut(|cache| cache.set_alignment_lines(lines, size));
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
            self.update_bits(0, CONSTRAINTS_MOVE_BIT);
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
            self.apply_stored_bits(&measured, false, 0);
            return;
        }
        let mut rekeyed = false;
        let valid = self.flag(HAS_MEASUREMENT_BIT);
        self.with_cache_mut(|cache| {
            if valid
                && cache
                    .rekey_valid(constraints, Some(measured), prev_size)
                    .is_some()
            {
                rekeyed = true;
                return;
            }
            cache.repack(|_, measured_box| {
                CachedMeasurement::pack_valid(
                    constraints,
                    measured,
                    CompactHold::None,
                    measured_box,
                )
            });
        });
        if !rekeyed {
            self.apply_stored_bits(&measured, false, 0);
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
            let key = self.with_cache_mut(|cache| cache.rekey_valid(constraints, None, size));
            if key == Some(KeyMatch::Held) {
                self.update_bits(0, CONSTRAINTS_MOVE_BIT);
            }
            return;
        }
        let plain_empty = self.with_cache_mut(|cache| {
            cache.set_empty_constraints(constraints);
            cache.is_unboxed_empty()
        });
        self.set_flag(PLAIN_EMPTY_BIT, plain_empty);
    }

    // Stores `measured` for `constraints` and the other constraints that
    // `hold` names.
    pub(crate) fn store_held_measurement(
        &self,
        constraints: Constraints,
        measured: MeasuredNode,
        MeasuredHold { hold, alone }: MeasuredHold,
        ignores_child_sizes: bool,
    ) {
        let mut hold_bits = if alone { HOLDS_ALONE_BIT } else { 0 };
        if self.flag(PLAIN_EMPTY_BIT) {
            let packed = CachedMeasurement::pack_valid(
                constraints,
                measured,
                CompactHold::pack(hold, constraints, measured, None),
                None,
            );
            // `PLAIN_EMPTY_BIT` guarantees unboxed `Empty` (no heap ownership).
            std::mem::forget(self.cache.replace(packed));
            self.apply_stored_bits(&measured, ignores_child_sizes, hold_bits);
            return;
        }
        let bits = self.revision_and_flags.get();
        self.with_cache_mut(|cache| {
            // A hold that covers the old one leaves the parent's true: that
            // came from less.
            if (bits & HOLD_STAYS_BIT) != 0
                && cache
                    .valid_size_and_hold(measured.size())
                    .is_none_or(|(_, old)| hold.is_some_and(|hold| covers(hold, old)))
            {
                hold_bits |= HOLD_STAYS_BIT;
            }
            // Nothing asks whether they move when the hold comes from the
            // node alone.
            if hold.is_none() {
                hold_bits |= bits & CONSTRAINTS_MOVE_BIT;
            } else if !alone && cache.last_constraints() != constraints {
                hold_bits |= CONSTRAINTS_MOVE_BIT;
            }
            cache.repack(|hold_box, measured_box| {
                CachedMeasurement::pack_valid(
                    constraints,
                    measured,
                    CompactHold::pack(hold, constraints, measured, hold_box),
                    measured_box,
                )
            });
        });
        self.apply_stored_bits(&measured, ignores_child_sizes, hold_bits);
    }

    // Keeps the measurement the cache holds for its own constraints alone: a
    // child of the node changed, and under the other ones it held for the
    // child may measure differently. Whether it held for others.
    pub(crate) fn forget_held_constraints(&self, size: crate::modifier::Size) -> bool {
        if self.held_size_and_hold(size).is_none() {
            return false;
        }
        let (Some(constraints), Some(measured)) =
            (self.measured_constraints(), self.held_measurement(size))
        else {
            return false;
        };
        let hold = MeasuredHold::default();
        self.store_held_measurement(constraints, measured, hold, self.ignores_child_sizes());
        true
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
