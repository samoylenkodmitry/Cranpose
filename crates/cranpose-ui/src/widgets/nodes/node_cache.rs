//! The measurement cache of a layout node and its dirty flags.

use std::cell::Cell;
#[cfg(target_pointer_width = "64")]
use std::num::NonZeroU32;

use cranpose_ui_layout::{AlignmentLines, BoundRange, Constraints, ConstraintsHold};

#[cfg(not(target_pointer_width = "64"))]
use super::cold_measurement::ColdMeasurement;
use super::{
    layout_dirt::{DescendantDirt, LayoutDirt},
    measurement_words::{Contents, HoldForms, Key, MeasuredHold, MeasurementWords},
};
use crate::{
    layout::{MeasuredNode, OwnSize},
    modifier::{Point, Size},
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
// Clear while the cache holds no measurement to serve; a measurement the
// cache let go of stays there for `held_measurement` alone.
const HAS_MEASUREMENT_BIT: u8 = 1 << 6;
// Set until the first measurement.
const EMPTY_BIT: u8 = 1 << 7;
const DIRT_BITS_MASK: u8 =
    DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT | DIRT_DESC_LAYOUT_BIT | DIRT_DESC_MEASURE_BIT;
const SELF_DIRT_BITS_SHIFTED: u32 = ((DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT) as u32) << FLAGS_SHIFT;
const ANY_DIRT_BITS_SHIFTED: u32 = (DIRT_BITS_MASK as u32) << FLAGS_SHIFT;
const MEASURE_UNCLEAN_MASK_SHIFTED: u32 =
    ((DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT | DIRT_DESC_LAYOUT_BIT | EMPTY_BIT) as u32) << FLAGS_SHIFT;
const PLAIN_EMPTY_MASK_SHIFTED: u32 = ((EMPTY_BIT | INTRINSICS_READ_BIT) as u32) << FLAGS_SHIFT;
const EMPTY_BIT_SHIFTED: u32 = (EMPTY_BIT as u32) << FLAGS_SHIFT;
const REVISION_MASK: u32 = (1 << 15) - 1;
// Mirrored on `LayoutParts` so unchanged layout nodes bypass `MemoryApplier`
// lookups, coordinator sync and child rebinding on steady frames, and kept
// leaves check emptiness without borrowing `runtime_state`.
const HAS_CHILDREN_BIT: u32 = 1 << 15;
const CHILDREN_DIRTY_BIT: u32 = 1 << 16;
const MODIFIER_DIRTY_BIT: u32 = 1 << 17;
// Set while `cold.intrinsics` holds cached results for an `IntrinsicSize`
// modifier link inside this node's chain.
pub(super) const HAS_INNER_INTRINSICS_BIT: u32 = 1 << 18;
pub(super) const INTRINSICS_READ_BIT_SHIFTED: u32 = (INTRINSICS_READ_BIT as u32) << FLAGS_SHIFT;
const DIRECT_SYNC_MASK: u32 = CHILDREN_DIRTY_BIT | MODIFIER_DIRTY_BIT;
const INITIAL_SYNC_DIRTY_BITS: u32 = MODIFIER_DIRTY_BIT;
const ALL_SYNC_DIRTY_BITS: u32 = CHILDREN_DIRTY_BIT | MODIFIER_DIRTY_BIT;
// Set while the node gets other constraints than at its measure before: its
// hold is of use.
const CONSTRAINTS_MOVE_BIT: u32 = 1 << 19;
// Set while the hold of the measurement comes from the node's own modifiers:
// no change of a child changes it.
const HOLDS_ALONE_BIT: u32 = 1 << 20;
// Set by `watch_hold` and cleared by a store of another hold.
const HOLD_STAYS_BIT: u32 = 1 << 21;
pub(super) const HAS_NONZERO_OFFSET_BIT: u32 = 1 << 22;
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

// Whether a measure keeps or drops cached intrinsic sizes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntrinsicCache {
    Keep,
    Drop,
}

// Whether a measure needs its hold and whether a general chain should retry
// once when a changed text answers its first hold query with `None`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HoldDemand {
    Skip,
    Once,
    Retry,
}

// Result of looking up a measurement for keeping or reusing a clean leaf.
pub(crate) enum KeptOrLeaf {
    Kept(MeasuredNode),
    Leaf(MeasuredNode),
}

// Cache state for a child measure lookup in one load of `revision_and_flags`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MeasureCacheState {
    Clean,
    DirectPlainEmpty,
    Dirty,
}

// How the measurement of a cache serves the constraints it is asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    // It was made under them.
    Same,
    // It was made under others and holds for them.
    Held,
    Missed,
}

fn covers(hold: ConstraintsHold, other: ConstraintsHold) -> bool {
    hold == other || hold.intersect(other) == Some(other)
}

pub(crate) struct NodeCache {
    pub(super) words: Cell<MeasurementWords>,
    // `None` when empty, `Some(id)` = O(1) slot `id - 1` into
    // `UiThreadState::cold_measurements`. On 32-bit targets, a boxed
    // `ColdMeasurement` is already 4 B inline and needs no slab.
    #[cfg(target_pointer_width = "64")]
    pub(super) cold_slot: Cell<Option<NonZeroU32>>,
    #[cfg(not(target_pointer_width = "64"))]
    pub(super) cold: Cell<Option<Box<ColdMeasurement>>>,
    // Bits 0..15: `revision` (counts clears and drops so a parent's record
    // detects recycled parts); bit 15: whether the node has bound children;
    // bits 16..18: mirrored children/modifier sync-dirty flags;
    // bits 19..22: the hold's flags; bits 22..24:
    // whether the node has an offset and whether its baselines were read;
    // bits 24..32: `LayoutDirt`, intrinsic/ignore, and cache occupancy flags.
    pub(super) revision_and_flags: Cell<u32>,
    epoch: Cell<u32>,
}

const _: () = assert!(size_of::<NodeCache>() <= 36, "NodeCache stays at most 36 B");

#[cfg(target_pointer_width = "64")]
impl Drop for NodeCache {
    #[inline]
    fn drop(&mut self) {
        if self.cold_slot.get().is_some() {
            self.clear_cold();
        }
    }
}

impl Default for NodeCache {
    fn default() -> Self {
        Self {
            words: Cell::default(),
            #[cfg(target_pointer_width = "64")]
            cold_slot: Cell::new(None),
            #[cfg(not(target_pointer_width = "64"))]
            cold: Cell::default(),
            revision_and_flags: Cell::new(
                INITIAL_SYNC_DIRTY_BITS
                    | (u32::from(DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT | EMPTY_BIT) << FLAGS_SHIFT),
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
    pub(super) fn update_bits(&self, clear: u32, set: u32) {
        self.revision_and_flags
            .set((self.revision_and_flags.get() & !clear) | set);
    }

    #[inline]
    fn apply_stored_bits(
        &self,
        current_bits: u32,
        ignores_child_sizes: bool,
        set_bits: u32,
        extra_clear: u32,
    ) {
        let clear = CONSTRAINTS_MOVE_BIT
            | HOLDS_ALONE_BIT
            | HOLD_STAYS_BIT
            | HAS_NONZERO_OFFSET_BIT
            | extra_clear
            | (u32::from(EMPTY_BIT | IGNORES_CHILD_SIZES_BIT) << FLAGS_SHIFT);
        let flags = HAS_MEASUREMENT_BIT
            | if ignores_child_sizes {
                IGNORES_CHILD_SIZES_BIT
            } else {
                0
            };
        self.revision_and_flags
            .set((current_bits & !clear) | (u32::from(flags) << FLAGS_SHIFT) | set_bits);
    }

    #[inline]
    fn flag(&self, bit: u8) -> bool {
        (self.flags_byte() & bit) != 0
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
        self.forget_intrinsics();
    }

    #[inline]
    pub(crate) fn mark_needs_layout(&self) {
        self.update_bits(0, u32::from(DIRT_LAYOUT_BIT) << FLAGS_SHIFT);
    }

    #[cfg(test)]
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
    pub(crate) fn has_self_dirt(&self) -> bool {
        (self.revision_and_flags.get() & SELF_DIRT_BITS_SHIFTED) != 0
    }

    #[inline]
    pub(crate) fn has_any_dirt(&self) -> bool {
        (self.revision_and_flags.get() & ANY_DIRT_BITS_SHIFTED) != 0
    }

    #[inline]
    pub(crate) fn measure_cache_state(&self, cache_floor: u32) -> MeasureCacheState {
        let bits = self.revision_and_flags.get();
        if (bits & MEASURE_UNCLEAN_MASK_SHIFTED) == 0 {
            if cache_floor == 0 || !self.is_epoch_stale(cache_floor) {
                return MeasureCacheState::Clean;
            }
        } else if (bits & (DIRECT_SYNC_MASK | PLAIN_EMPTY_MASK_SHIFTED)) == EMPTY_BIT_SHIFTED {
            return MeasureCacheState::DirectPlainEmpty;
        }
        MeasureCacheState::Dirty
    }

    #[inline]
    pub(crate) fn is_clean_for_pass(&self, cache_floor: u32) -> bool {
        self.measure_cache_state(cache_floor) == MeasureCacheState::Clean
    }

    #[inline]
    pub(crate) fn is_stale_for_pass(&self, cache_floor: u32) -> bool {
        self.has_self_dirt() || (cache_floor != 0 && self.is_epoch_stale(cache_floor))
    }

    #[inline]
    pub(crate) fn clear_measure_and_layout_dirt(&self) {
        self.update_bits(ANY_DIRT_BITS_SHIFTED, 0);
    }

    #[inline]
    fn clear_flags(&self, flags: u8) {
        self.update_bits(u32::from(flags) << FLAGS_SHIFT, 0);
    }

    pub(crate) fn clear(&self) {
        self.advance_revision();
        self.epoch.set(0);
        self.forget_intrinsics();
        self.clear_flags(HAS_MEASUREMENT_BIT | INTRINSICS_READ_BIT | IGNORES_CHILD_SIZES_BIT);
    }

    // Makes the cache that of a node not measured yet; the revision counts on.
    pub(crate) fn start_over(&self) {
        self.epoch.set(0);
        self.clear_cold();
        self.words.set(MeasurementWords::default());
        let revision = self.revision_and_flags.get() & REVISION_MASK;
        let flags = DIRT_MEASURE_BIT | DIRT_LAYOUT_BIT | EMPTY_BIT;
        self.revision_and_flags
            .set(revision | INITIAL_SYNC_DIRTY_BITS | (u32::from(flags) << FLAGS_SHIFT));
    }

    #[inline]
    pub(crate) fn is_direct_ready(&self) -> bool {
        (self.revision_and_flags.get() & DIRECT_SYNC_MASK) == 0
    }

    #[inline]
    pub(crate) fn is_clean_leaf(&self) -> bool {
        (self.revision_and_flags.get() & (CHILDREN_DIRTY_BIT | HAS_CHILDREN_BIT)) == 0
    }

    #[inline]
    pub(crate) fn has_children(&self) -> bool {
        (self.revision_and_flags.get() & HAS_CHILDREN_BIT) != 0
    }

    #[inline]
    pub(crate) fn mark_has_children(&self) {
        self.update_bits(0, HAS_CHILDREN_BIT);
    }

    #[inline]
    pub(crate) fn clear_has_children(&self) {
        self.update_bits(HAS_CHILDREN_BIT, 0);
    }

    #[inline]
    pub(crate) fn children_dirty(&self) -> bool {
        (self.revision_and_flags.get() & CHILDREN_DIRTY_BIT) != 0
    }

    #[inline]
    pub(crate) fn modifier_dirty(&self) -> bool {
        (self.revision_and_flags.get() & MODIFIER_DIRTY_BIT) != 0
    }

    #[inline]
    pub(crate) fn mark_children_dirty(&self) {
        self.update_bits(0, CHILDREN_DIRTY_BIT);
    }

    #[inline]
    pub(crate) fn clear_children_dirty(&self) {
        self.update_bits(CHILDREN_DIRTY_BIT, 0);
    }

    #[inline]
    pub(crate) fn mark_modifier_dirty(&self) {
        self.update_bits(0, MODIFIER_DIRTY_BIT);
    }

    #[inline]
    pub(crate) fn clear_modifier_dirty(&self) {
        self.update_bits(MODIFIER_DIRTY_BIT, 0);
    }

    #[inline]
    pub(crate) fn mark_all_sync_dirty(&self) {
        self.update_bits(0, ALL_SYNC_DIRTY_BITS);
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

    // Lets go of what the cache holds from an earlier epoch.
    #[inline]
    pub(crate) fn activate(&self, epoch: u32) {
        if self.epoch.get() == epoch {
            return;
        }
        self.epoch.set(epoch);
        self.forget_intrinsics();
        self.clear_flags(HAS_MEASUREMENT_BIT);
    }

    // Whether this cache's epoch is behind `cache_floor` (global cache
    // invalidation) or has never been measured.
    #[inline]
    pub(crate) fn is_epoch_stale(&self, cache_floor: u32) -> bool {
        let epoch = self.epoch.get();
        epoch == 0 || (cache_floor != 0 && epoch.wrapping_sub(cache_floor) >= (1u32 << 31))
    }

    // Activates `epoch` and clears the current measurement in a single flag
    // update before a fresh measure runs. Cached intrinsic values are dropped
    // when unclean, while `INTRINSICS_READ_BIT` stays set so a subsequent
    // bottom-up pass still knows an ancestor read this node's intrinsics
    // (including earlier in this very pass, before measuring the node).
    #[inline]
    pub(crate) fn prepare_measure(&self, epoch: u32, intrinsics: IntrinsicCache) {
        self.epoch.set(epoch);
        if intrinsics == IntrinsicCache::Drop {
            self.forget_intrinsics();
        }
        self.clear_flags(HAS_MEASUREMENT_BIT | IGNORES_CHILD_SIZES_BIT);
    }

    // Activates a cache that `is_plain_empty`: the epoch alone changes.
    #[inline]
    pub(crate) fn set_epoch(&self, epoch: u32) {
        self.epoch.set(epoch);
    }

    // The node's last measurement, whatever constraints it was made under:
    // the one the cache holds, or else the one it last let go of. `size` is
    // the node's own.
    #[inline]
    pub(crate) fn held_measurement(&self, size: Size) -> Option<MeasuredNode> {
        if self.flag(EMPTY_BIT) {
            return None;
        }
        let words = self.words.get();
        if words.contents().has(Contents::COLD_SEEN) {
            return Some(self.cold_seen());
        }
        Some(MeasuredNode {
            size,
            offset: Point::default(),
            alignment_lines: words.alignment_lines(),
            own_size: OwnSize::AsSeen,
        })
    }

    // The size of the last measurement as the parent sees it. `size` is the
    // node's own.
    #[inline]
    pub(crate) fn seen_size(&self, size: Size) -> Size {
        if self.words.get().contents().has(Contents::COLD_SEEN) {
            return self.cold_seen().size;
        }
        size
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

    // Whether a measure under `constraints` needs its hold: the first
    // measure, a watched hold, moving constraints, or constraints that differ
    // from the last measurement.
    #[inline]
    pub(crate) fn hold_demand(&self, constraints: Constraints) -> HoldDemand {
        let bits = self.revision_and_flags.get();
        if (bits & (u32::from(EMPTY_BIT) << FLAGS_SHIFT)) != 0 {
            return HoldDemand::Once;
        }
        if (bits & (HOLD_STAYS_BIT | CONSTRAINTS_MOVE_BIT)) != 0
            || !self.same_last_constraints(constraints)
        {
            return HoldDemand::Retry;
        }
        HoldDemand::Skip
    }

    #[inline]
    fn same_last_constraints(&self, constraints: Constraints) -> bool {
        let words = self.words.get();
        if words.contents().has(Contents::COLD_KEY) {
            return self.last_constraints() == constraints;
        }
        words.key().is_of(constraints)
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
    pub(crate) fn held_offset(&self) -> Option<Point> {
        let bits = self.revision_and_flags.get();
        if (bits & (u32::from(EMPTY_BIT) << FLAGS_SHIFT)) != 0 {
            return None;
        }
        if (bits & HAS_NONZERO_OFFSET_BIT) == 0 {
            return Some(Point::default());
        }
        Some(self.cold_seen().offset)
    }

    #[inline]
    pub(crate) fn has_plain_zero_offset(&self) -> bool {
        (self.revision_and_flags.get() & (EMPTY_BIT_SHIFTED | HAS_NONZERO_OFFSET_BIT)) == 0
    }

    #[inline]
    pub(crate) fn holds_all_lines(&self) -> bool {
        (self.revision_and_flags.get() & HOLDS_ALL_LINES_BIT) != 0
    }

    // Puts `lines`, the node's own baselines and those of its children, into
    // the measurement that the cache holds.
    pub(crate) fn hold_all_lines(&self, lines: AlignmentLines, size: Size) {
        self.update_bits(0, HOLDS_ALL_LINES_BIT);
        let Some(measured) = self.held_measurement(size) else {
            return;
        };
        if measured.alignment_lines != lines {
            let measured = MeasuredNode {
                alignment_lines: lines,
                ..measured
            };
            self.write(
                self.last_constraints(),
                &measured,
                &MeasuredHold::from_option(self.hold(size)),
            );
        }
    }

    // The other constraints for which the last measurement holds, whatever
    // became of it.
    fn hold(&self, size: Size) -> Option<ConstraintsHold> {
        let words = self.words.get();
        if !words.contents().has(Contents::ANY_HOLD) {
            return None;
        }
        if words.contents().has(Contents::COLD_HOLD) {
            return self.cold_asked()?.hold;
        }
        words.hold(self.seen_size(size))
    }

    // Writes `measured`, made under `constraints`, over the measurement
    // before.
    fn write(&self, constraints: Constraints, measured: &MeasuredNode, hold: &MeasuredHold) {
        if MeasurementWords::try_store_with_alone(&self.words, constraints, measured, hold, 0)
            .is_none()
        {
            self.write_measured_cold(constraints, measured, hold);
        }
    }

    #[inline]
    pub(crate) fn has_measurement(&self) -> bool {
        self.flag(HAS_MEASUREMENT_BIT)
    }

    // Whether the cache holds nothing of an earlier epoch.
    #[inline]
    pub(crate) fn is_plain_empty(&self) -> bool {
        (self.revision_and_flags.get() & PLAIN_EMPTY_MASK_SHIFTED) == EMPTY_BIT_SHIFTED
    }

    // Lets go of the measurement the cache holds, for a measure of the node
    // that replaces it. It stays there for `held_measurement` alone, until
    // the measure stores its own.
    #[inline]
    pub(crate) fn clear_measurement(&self) {
        self.clear_flags(HAS_MEASUREMENT_BIT | IGNORES_CHILD_SIZES_BIT);
    }

    // Drops the intrinsic sizes, which depend on every node below: one of
    // them changed. A parent's earlier read still counts for `has_intrinsics`.
    #[inline]
    pub(crate) fn forget_intrinsics(&self) {
        let mask = HAS_INNER_INTRINSICS_BIT | INTRINSICS_READ_BIT_SHIFTED;
        if (self.revision_and_flags.get() & mask) != 0 {
            self.clear_cached_intrinsics();
        }
    }

    #[inline]
    pub(crate) fn epoch(&self) -> u32 {
        self.epoch.get()
    }

    #[inline]
    pub(crate) fn lookup_keep_or_leaf(
        &self,
        constraints: Constraints,
        size: Size,
    ) -> Option<KeptOrLeaf> {
        let answer = self.ask(constraints, size);
        if answer == Answer::Missed {
            return None;
        }
        if self.is_clean_leaf() {
            if answer == Answer::Held {
                self.move_key(constraints, size);
            }
            if self.has_any_dirt() {
                self.clear_layout_dirt();
            }
            return self.held_measurement(size).map(KeptOrLeaf::Leaf);
        }
        self.held_measurement(size).map(KeptOrLeaf::Kept)
    }

    // The measurement the cache holds for `constraints`: one made under
    // them, or one whose hold contains them. A caller asks only while the
    // node and everything below it are clean. `size` is the node's own, here
    // and below.
    #[inline]
    pub(crate) fn measurement_for(
        &self,
        constraints: Constraints,
        size: Size,
    ) -> Option<MeasuredNode> {
        match self.ask(constraints, size) {
            Answer::Same | Answer::Held => self.held_measurement(size),
            Answer::Missed => None,
        }
    }

    // Whether the cache holds a measurement for `constraints`, as
    // `measurement_for` finds it. It is one for `constraints` from here on,
    // as `store_kept_measurement` makes it.
    #[inline]
    pub(crate) fn reuse_for(&self, constraints: Constraints, size: Size) -> bool {
        match self.ask(constraints, size) {
            Answer::Same => true,
            Answer::Held => {
                self.move_key(constraints, size);
                true
            }
            Answer::Missed => false,
        }
    }

    #[inline]
    fn ask(&self, constraints: Constraints, size: Size) -> Answer {
        if !self.flag(HAS_MEASUREMENT_BIT) {
            return Answer::Missed;
        }
        let words = self.words.get();
        if words.contents().has(Contents::COLD) {
            return self.ask_cold(constraints, size);
        }
        if words.key().is_of(constraints) {
            return Answer::Same;
        }
        let holds = match words.hold_forms() {
            HoldForms::None => false,
            HoldForms::Sized => words.sized_hold_contains(constraints, size),
            HoldForms::WithValues => self.hold_contains(constraints, size),
        };
        if holds { Answer::Held } else { Answer::Missed }
    }

    // Out of line and from the cache's own words, so an ask of the others
    // copies none of them.
    #[inline(never)]
    fn hold_contains(&self, constraints: Constraints, size: Size) -> bool {
        self.words.get().hold_contains(constraints, size)
    }

    #[cold]
    #[inline(never)]
    fn ask_cold(&self, constraints: Constraints, size: Size) -> Answer {
        if self.last_constraints() == constraints {
            return Answer::Same;
        }
        match self.hold(size) {
            Some(hold) if hold.contains(constraints) => Answer::Held,
            _ => Answer::Missed,
        }
    }

    // Makes the measurement the cache holds one for `constraints`, for which
    // it holds. Out of line: in a caller's loop the key of `constraints` would
    // be made ahead of it, for every ask.
    #[inline(never)]
    fn move_key(&self, constraints: Constraints, size: Size) {
        self.update_bits(0, CONSTRAINTS_MOVE_BIT);
        let words = self.words.get();
        match Key::of(constraints) {
            Some(key) if !words.contents().has(Contents::COLD_ASKED) => {
                self.words.set(words.moved_to(key));
            }
            _ => self.write_key(constraints, size),
        }
    }

    // Makes the last measurement one for `constraints`, with the hold it has.
    #[cold]
    #[inline(never)]
    fn write_key(&self, constraints: Constraints, size: Size) {
        if let Some(measured) = self.held_measurement(size) {
            self.write(
                constraints,
                &measured,
                &MeasuredHold::from_option(self.hold(size)),
            );
        }
    }

    // The constraints of the measurement the cache holds.
    #[inline]
    pub(crate) fn measured_constraints(&self) -> Option<Constraints> {
        self.flag(HAS_MEASUREMENT_BIT)
            .then(|| self.last_constraints())
    }

    // The constraints last stored in the cache, even after retirement or clear.
    #[inline]
    pub(crate) fn last_constraints(&self) -> Constraints {
        let words = self.words.get();
        if words.contents().has(Contents::COLD_KEY)
            && let Some(asked) = self.cold_asked()
        {
            return asked.constraints;
        }
        words.key().constraints()
    }

    // Whether a parent read intrinsic sizes from this cache.
    #[inline]
    pub(crate) fn has_intrinsics(&self) -> bool {
        self.flag(INTRINSICS_READ_BIT)
    }

    // The size of the measurement the cache holds, with the other
    // constraints it holds for.
    #[inline]
    pub(crate) fn held_size_and_hold(&self, size: Size) -> Option<(Size, ConstraintsHold)> {
        if !self.flag(HAS_MEASUREMENT_BIT) {
            return None;
        }
        Some((self.seen_size(size), self.hold(size)?))
    }

    // Whether the cache holds a sized inline hold whose max bounds are simply
    // `[size.width, inf)` and `[size.height, inf)`.
    #[inline]
    pub(crate) fn has_sized_hold(&self) -> bool {
        if !self.flag(HAS_MEASUREMENT_BIT) {
            return false;
        }
        let words = self.words.get();
        let contents = words.contents();
        contents.has(Contents::ANY_HOLD)
            && !contents.has(Contents::COLD_MAX_RANGE)
            && words.are_sized_forms()
    }

    // The max-bound hold ranges of the last measurement, without building
    // the min-bound ranges when a parent only intersects max bounds.
    #[inline]
    pub(crate) fn held_max_ranges(&self, size: Size) -> Option<(BoundRange, BoundRange)> {
        if !self.flag(HAS_MEASUREMENT_BIT) {
            return None;
        }
        let words = self.words.get();
        let contents = words.contents();
        if !contents.has(Contents::ANY_HOLD) {
            return None;
        }
        if !contents.has(Contents::COLD_MAX_RANGE) && words.are_sized_forms() {
            return Some((BoundRange::from(size.width), BoundRange::from(size.height)));
        }
        self.held_max_ranges_cold(words, size)
    }

    // Stores `measured` for `constraints`. When the cache holds the same
    // measurement, its hold stays with it, as does whether it ignores its
    // children's sizes. `prev_size` is the node's own size before.
    pub(crate) fn store_measurement(
        &self,
        constraints: Constraints,
        measured: MeasuredNode,
        prev_size: Size,
    ) {
        if self.flag(HAS_MEASUREMENT_BIT) && self.held_measurement(prev_size) == Some(measured) {
            if self.last_constraints() != constraints {
                self.write_key(constraints, prev_size);
            }
            return;
        }
        self.write(constraints, &measured, &MeasuredHold::None);
        let offset_bit = if (measured.offset.x.to_bits() | measured.offset.y.to_bits()) != 0 {
            HAS_NONZERO_OFFSET_BIT
        } else {
            0
        };
        self.apply_stored_bits(self.revision_and_flags.get(), false, offset_bit, 0);
    }

    // Keeps the measurement the cache holds, with its hold, for
    // `constraints`, for which it holds: a walk over its children found it
    // the same.
    pub(crate) fn store_kept_measurement(&self, constraints: Constraints, size: Size) {
        if self.flag(HAS_MEASUREMENT_BIT) {
            if self.last_constraints() != constraints {
                self.move_key(constraints, size);
            }
        } else if self.flag(EMPTY_BIT) {
            self.write(constraints, &MeasuredNode::default(), &MeasuredHold::None);
        }
    }

    // Stores `measured` for `constraints` and the other constraints that
    // `hold` names.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn store_held_measurement(
        &self,
        constraints: Constraints,
        measured: &MeasuredNode,
        hold: &MeasuredHold,
        ignores_child_sizes: bool,
    ) {
        let bits = self.revision_and_flags.get();
        let mut hold_bits = if (bits & EMPTY_BIT_SHIFTED) == 0 {
            self.non_empty_hold_bits(bits, constraints, measured.size, hold)
        } else {
            0
        };
        let (current_bits, offset_bit) = if let Some(alone) = MeasurementWords::try_store_with_alone(
            &self.words,
            constraints,
            measured,
            hold,
            HOLDS_ALONE_BIT,
        ) {
            hold_bits |= alone;
            (bits, 0)
        } else {
            if hold.alone() {
                hold_bits |= HOLDS_ALONE_BIT;
            }
            self.write_held_measurement_cold(constraints, measured, hold)
        };
        self.apply_stored_bits(
            current_bits,
            ignores_child_sizes,
            hold_bits | offset_bit,
            ANY_DIRT_BITS_SHIFTED,
        );
    }

    #[cold]
    #[inline(never)]
    fn non_empty_hold_bits(
        &self,
        bits: u32,
        constraints: Constraints,
        size: Size,
        hold: &MeasuredHold,
    ) -> u32 {
        let mut hold_bits = 0;
        if bits & HOLD_STAYS_BIT != 0 && self.stays_held(constraints, hold, size) {
            hold_bits |= HOLD_STAYS_BIT;
        }
        // Nothing asks whether they move when the hold comes from the
        // node alone.
        if !hold.is_some() {
            hold_bits |= bits & CONSTRAINTS_MOVE_BIT;
        } else if !hold.alone() && !self.same_last_constraints(constraints) {
            hold_bits |= CONSTRAINTS_MOVE_BIT;
        }
        hold_bits
    }

    // Whether `hold` covers the hold before. It then leaves the parent's
    // true: that came from less.
    #[cold]
    #[inline(never)]
    fn stays_held(&self, constraints: Constraints, hold: &MeasuredHold, size: Size) -> bool {
        let hold = hold.to_constraints_hold(constraints, size);
        self.hold(size)
            .is_none_or(|old| hold.is_some_and(|hold| covers(hold, old)))
    }

    // Keeps the measurement the cache holds for its own constraints alone: a
    // child of the node changed, and under the other ones it held for the
    // child may measure differently. Whether it held for others.
    pub(crate) fn forget_held_constraints(&self) -> bool {
        let words = self.words.get();
        if !self.flag(HAS_MEASUREMENT_BIT) || !words.contents().has(Contents::ANY_HOLD) {
            return false;
        }
        self.words.set(words.without_hold());
        self.update_bits(HOLDS_ALONE_BIT | HOLD_STAYS_BIT, 0);
        true
    }

    // Whether the measurement the cache holds ignores its children's sizes.
    #[inline]
    pub(crate) fn ignores_child_sizes(&self) -> bool {
        self.flag(IGNORES_CHILD_SIZES_BIT)
    }

    #[inline]
    pub(crate) fn mark_intrinsics_read(&self) {
        self.update_bits(0, INTRINSICS_READ_BIT_SHIFTED);
    }
}
