// A parent's record of each child it measures, and the bind of the
// records to the children before a pass over them.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MemoryApplier, NodeError, NodeId, NodeIdCell};
use cranpose_ui_layout::{Constraints, FlexParentData, ParentData};
use smallvec::SmallVec;

use super::{CacheQuery, LayoutBuilderState, MeasuredNode};
use crate::{
    modifier::{Point, SharedParentData},
    render_state::AppContext,
    subcompose_layout::{SubcomposeLayoutNode, SubcomposeSlot},
    thread_state::{self, UiThreadState},
    widgets::nodes::{
        ChildSpan, ChildSpanEntry, IntrinsicKind, LayoutCells, LayoutNode, LayoutParts,
        PackedChildId, PartsHandle, PartsIndex, PartsRef, PartsSlab, decode_entry,
    },
};

mod child_list;
mod placements;

pub(super) use child_list::ChildList;
pub(super) use placements::{
    clear_measured_this_pass, index_placements, inherited_alignment_lines, place_measured_children,
    place_measured_children_with_lines,
};

#[derive(Clone, Copy)]
enum ChildZIndex {
    Zero,
    NonZero,
}

impl ChildZIndex {
    #[inline]
    fn of(z: f32) -> Self {
        if z != 0.0 { Self::NonZero } else { Self::Zero }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::layout) enum ChildPass {
    // A measure of the node, which records how it read each child, for a
    // later keep of its measurement.
    #[default]
    Measure,
    // An intrinsic size of the node, which its parent asks: the record of
    // the node's last measure stays as it was.
    Intrinsics,
}

impl ChildPass {
    #[inline]
    pub(super) fn measures(self) -> bool {
        self == Self::Measure
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the bind of a parent's child records in their file"
)]
impl LayoutBuilderState {
    pub(super) fn bind_layout_children(
        &self,
        applier: &mut MemoryApplier,
        parent: &PartsRef,
        child_ids: &[PackedChildId],
        pass: ChildPass,
    ) -> Result<ChildList, NodeError> {
        let parent_handle = parent.handle();
        let mut dropped_data: SmallVec<[SharedParentData; 2]> = SmallVec::new();
        if child_ids.is_empty() {
            if let Some(old_span) = parent.slot().children.take() {
                thread_state::with_state(|state| {
                    let slab = state.parts_slab.borrow();
                    let mut pool = state.child_spans.borrow_mut();
                    release_span_entries(
                        parent_handle,
                        pool.entries(old_span),
                        state,
                        &slab,
                        &mut dropped_data,
                    );
                    pool.free(old_span);
                });
            }
            drop(dropped_data);
            return Ok(ChildList::empty(parent_handle));
        }

        let result = thread_state::with_state(|state| -> Result<ChildList, NodeError> {
            let slab = state.parts_slab.borrow();
            let mut pool = state.child_spans.borrow_mut();
            let mut span = pool.ensure_capacity(parent.child_span(), child_ids.len());
            parent.set_child_span(Some(span));

            let mut bound = 0usize;
            let mut any_parent_data = false;
            for child in child_ids {
                let child_id = child.id();
                if let Some(existing_handle) = pool.get(span, bound)
                    && let Some(child_slot) = slab.live_slot(existing_handle)
                    && child_slot.parts.record().node_id.get() == Some(child_id)
                    && child_slot.parts.rebind_unchanged(parent_handle, pass, self)
                {
                    any_parent_data |= child_slot.parts.record().has_parent_data();
                    bound += 1;
                    continue;
                }
                let Some(binding) = read_child_binding(applier, child_id)? else {
                    continue;
                };
                let updated_span = place_handle_at(&mut pool, span, bound, binding.handle);
                if updated_span != span {
                    span = updated_span;
                    parent.set_child_span(Some(span));
                }
                if let Some(child_slot) = slab.live_slot(binding.handle) {
                    child_slot.parts.bind_child(
                        (child_id, binding.handle.index()),
                        &binding,
                        (parent_handle, pass),
                        self,
                        (state, &slab),
                        &mut dropped_data,
                    );
                    any_parent_data |= child_slot.parts.record().has_parent_data();
                }
                bound += 1;
            }

            let current_len = pool.len(span);
            if bound < current_len {
                let tail = &pool.entries(span)[bound..];
                release_span_entries(parent_handle, tail, state, &slab, &mut dropped_data);
                if bound == 0 {
                    parent.set_child_span(None);
                    pool.free(span);
                    return Ok(ChildList::empty(parent_handle));
                }
                pool.truncate(span, bound);
            }
            let list = ChildList::from_bound(parent_handle, (bound > 0).then_some(span), bound);
            Ok(if any_parent_data {
                list.with_parent_data()
            } else {
                list
            })
        });
        drop(dropped_data);
        result
    }
}

fn read_child_binding(
    applier: &mut MemoryApplier,
    child_id: NodeId,
) -> Result<Option<LayoutChildBinding>, NodeError> {
    match applier.with_node::<LayoutNode, _>(child_id, |child| LayoutChildBinding {
        handle: child.parts_handle(),
        layout_node: true,
        parent_data: child.parent_data(),
    }) {
        Ok(binding) => Ok(Some(binding)),
        Err(NodeError::TypeMismatch { .. }) => {
            match applier.with_node::<SubcomposeLayoutNode, _>(child_id, |child| {
                LayoutChildBinding {
                    handle: child.parts_handle(),
                    layout_node: false,
                    parent_data: child.parent_data(),
                }
            }) {
                Ok(binding) => Ok(Some(binding)),
                Err(NodeError::TypeMismatch { .. } | NodeError::Missing { .. }) => Ok(None),
                Err(err) => Err(err),
            }
        }
        Err(NodeError::Missing { .. }) => Ok(None),
        Err(err) => Err(err),
    }
}

fn place_handle_at(
    pool: &mut crate::widgets::nodes::ChildSpanPool,
    span: ChildSpan,
    position: usize,
    handle: PartsHandle,
) -> ChildSpan {
    let len = pool.len(span);
    if position == len {
        return pool.push(span, handle);
    }
    if pool.get(span, position) == Some(handle) {
        return span;
    }
    let existing = pool.entries(span)[position..]
        .iter()
        .position(|&pair| decode_entry(pair) == Some(handle))
        .map(|offset| position + offset);
    let (span, from) = match existing {
        Some(from) => (span, from),
        None => {
            let span = pool.push(span, handle);
            (span, len)
        }
    };
    pool.swap(span, position, from);
    span
}

fn release_span_entries(
    parent: PartsHandle,
    entries: &[ChildSpanEntry],
    state: &UiThreadState,
    slab: &PartsSlab,
    dropped_data: &mut SmallVec<[SharedParentData; 2]>,
) {
    for &pair in entries {
        if let Some(child_handle) = decode_entry(pair)
            && let Some(child_slot) = slab.live_slot(child_handle)
            && child_slot.parts.record().parent() == Some(parent)
            && let Some(data) = child_slot.parts.record().release_taking_parent_data_in(
                child_handle.index(),
                state,
                slab,
            )
        {
            dropped_data.push(data);
        }
    }
}

pub(super) struct LayoutChildBinding {
    pub(super) handle: PartsHandle,
    // Whether the child is a layout node, whose size and placed flag its
    // parent's measure writes: a subcompose node writes its own.
    pub(super) layout_node: bool,
    pub(super) parent_data: SharedParentData,
}

// Bit flags packed into the upper 12 bits of `LayoutChildMeasureState::revision_and_flags`.
const REVISION_MASK: u32 = (1 << 20) - 1;
const FLAGS_SHIFT: u32 = 20;
const FLAG_PASS_MEASURES: u32 = 1 << FLAGS_SHIFT;
const FLAG_BOUND_FRAME: u32 = 1 << (FLAGS_SHIFT + 1);
const FLAG_IN_PARENT_ZERO: u32 = 1 << (FLAGS_SHIFT + 2);
const FLAG_LAYOUT_NODE: u32 = 1 << (FLAGS_SHIFT + 3);
const FLAG_FORCE_REMEASURE: u32 = 1 << (FLAGS_SHIFT + 4);
const FLAG_READ_INTRINSICS: u32 = 1 << (FLAGS_SHIFT + 5);
const FLAG_MEASURED_THIS_PASS: u32 = 1 << (FLAGS_SHIFT + 6);
const FLAG_HAS_IN_PARENT: u32 = 1 << (FLAGS_SHIFT + 7);
const FLAG_COUNTED_Z_INDEX: u32 = 1 << (FLAGS_SHIFT + 8);
const FLAG_HAS_MEASURED_CONSTRAINTS: u32 = 1 << (FLAGS_SHIFT + 9);
const FLAG_HAS_PARENT_DATA: u32 = 1 << (FLAGS_SHIFT + 10);
const FLAG_HAS_SUBCOMPOSE_SLOT: u32 = 1 << (FLAGS_SHIFT + 11);

// A parent's record of one child. It sits in the child's parts, as a node
// has one parent: the parent lists the handles of its children in
// `ChildSpanPool` and reads and writes each child's record there.
pub(crate) struct LayoutChildMeasureState {
    // The child, `None` until a parent binds the record.
    node_id: NodeIdCell,
    // Low 20 bits: last bound cache revision; high 12 bits: `FLAG_*`.
    // Rare `SharedParentData` and `SubcomposeSlot` live in `UiThreadState`
    // keyed by `PartsIndex`, gated by `FLAG_HAS_PARENT_DATA` and
    // `FLAG_HAS_SUBCOMPOSE_SLOT`.
    revision_and_flags: Cell<u32>,
    // Handle of the parent that bound this record last.
    parent: Cell<Option<PartsHandle>>,
}

const _: () = assert!(
    size_of::<LayoutChildMeasureState>() <= 16,
    "LayoutChildMeasureState stays at most 16 B"
);

impl Default for LayoutChildMeasureState {
    fn default() -> Self {
        Self {
            node_id: NodeIdCell::new(None),
            revision_and_flags: Cell::new(FLAG_FORCE_REMEASURE),
            parent: Cell::new(None),
        }
    }
}

impl LayoutChildMeasureState {
    #[inline]
    fn flag(&self, bit: u32) -> bool {
        (self.revision_and_flags.get() & bit) != 0
    }

    #[inline]
    fn set_flag(&self, bit: u32, value: bool) {
        let bits = self.revision_and_flags.get();
        self.revision_and_flags
            .set(if value { bits | bit } else { bits & !bit });
    }

    #[inline]
    fn revision(&self) -> u32 {
        self.revision_and_flags.get() & REVISION_MASK
    }

    #[inline]
    fn set_revision(&self, revision: u32) {
        debug_assert!(revision <= REVISION_MASK, "cache revision fits in 20 bits");
        let flags = self.revision_and_flags.get() & !REVISION_MASK;
        self.revision_and_flags
            .set(flags | (revision & REVISION_MASK));
    }

    #[inline]
    pub(crate) fn is_bound(&self) -> bool {
        self.flag(FLAG_BOUND_FRAME)
    }

    #[inline]
    pub(crate) fn parent(&self) -> Option<PartsHandle> {
        self.parent.get()
    }

    #[inline]
    pub(super) fn subcompose_slot(&self, key: PartsIndex) -> Option<SubcomposeSlot> {
        self.flag(FLAG_HAS_SUBCOMPOSE_SLOT).then(|| {
            thread_state::with_state(|s| s.child_subcompose_slots.borrow().get(&key).copied())
        })?
    }

    pub(super) fn set_subcompose_slot(&self, key: PartsIndex, slot: Option<SubcomposeSlot>) {
        let Some(slot) = slot else {
            self.clear_subcompose_slot(key);
            return;
        };
        thread_state::with_state(|s| s.child_subcompose_slots.borrow_mut().insert(key, slot));
        self.set_flag(FLAG_HAS_SUBCOMPOSE_SLOT, true);
    }

    fn clear_subcompose_slot(&self, key: PartsIndex) {
        if self.flag(FLAG_HAS_SUBCOMPOSE_SLOT) {
            thread_state::with_state(|s| s.child_subcompose_slots.borrow_mut().remove(&key));
            self.set_flag(FLAG_HAS_SUBCOMPOSE_SLOT, false);
        }
    }

    #[inline]
    pub(super) fn is_layout_node(&self) -> bool {
        self.flag(FLAG_LAYOUT_NODE)
    }

    #[inline]
    pub(super) fn force_remeasure(&self) -> bool {
        self.flag(FLAG_FORCE_REMEASURE)
    }

    #[inline]
    pub(super) fn set_force_remeasure(&self, value: bool) {
        self.set_flag(FLAG_FORCE_REMEASURE, value);
    }

    #[inline]
    pub(super) fn read_intrinsics(&self) -> bool {
        self.flag(FLAG_READ_INTRINSICS)
    }

    #[inline]
    pub(super) fn set_read_intrinsics(&self, value: bool) {
        self.set_flag(FLAG_READ_INTRINSICS, value);
    }

    #[inline]
    pub(super) fn measured_this_pass(&self) -> bool {
        self.flag(FLAG_MEASURED_THIS_PASS)
    }

    #[inline]
    pub(super) fn set_measured_this_pass(&self, value: bool) {
        self.set_flag(FLAG_MEASURED_THIS_PASS, value);
    }

    #[inline]
    pub(super) fn take_measured_this_pass(&self) -> bool {
        let was = self.measured_this_pass();
        if was {
            self.set_measured_this_pass(false);
        }
        was
    }

    #[inline]
    pub(super) fn has_in_parent(&self) -> bool {
        self.flag(FLAG_HAS_IN_PARENT)
    }

    #[inline]
    pub(super) fn in_parent_offset_from(
        &self,
        parent_offset: Point,
        parts: &LayoutParts,
    ) -> Option<Point> {
        if !self.flag(FLAG_HAS_IN_PARENT) {
            return None;
        }
        if self.flag(FLAG_IN_PARENT_ZERO) {
            return Some(parent_offset);
        }
        let pos = parts.layout_state().position();
        let off = parts.cache().held_offset().unwrap_or_default();
        Some(Point {
            x: parent_offset.x + pos.x - off.x,
            y: parent_offset.y + pos.y - off.y,
        })
    }

    #[inline]
    pub(super) fn has_measured_constraints(&self) -> bool {
        self.flag(FLAG_HAS_MEASURED_CONSTRAINTS)
    }

    #[inline]
    pub(super) fn set_has_measured_constraints(&self, value: bool) {
        self.set_flag(FLAG_HAS_MEASURED_CONSTRAINTS, value);
    }

    pub(super) fn mark_in_parent_placed(&self) {
        self.revision_and_flags
            .set((self.revision_and_flags.get() | FLAG_HAS_IN_PARENT) & !FLAG_IN_PARENT_ZERO);
    }

    pub(super) fn mark_in_parent_origin(&self) {
        self.revision_and_flags
            .set(self.revision_and_flags.get() | FLAG_HAS_IN_PARENT | FLAG_IN_PARENT_ZERO);
    }

    pub(super) fn clear_in_parent(&self) {
        self.revision_and_flags
            .set(self.revision_and_flags.get() & !(FLAG_HAS_IN_PARENT | FLAG_IN_PARENT_ZERO));
    }

    // The child the record is of.
    pub(super) fn child_id(&self) -> NodeId {
        self.node_id.get().unwrap_or_default()
    }

    // Whether the pass that binds the record measures its parent.
    #[inline]
    pub(super) fn measures(&self) -> bool {
        self.flag(FLAG_PASS_MEASURES)
    }

    #[inline]
    pub(super) fn has_parent_data(&self) -> bool {
        self.flag(FLAG_HAS_PARENT_DATA)
    }

    #[inline]
    pub(super) fn flex_parent_data_in(
        &self,
        state: &UiThreadState,
        key: PartsIndex,
    ) -> Option<FlexParentData> {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return None;
        }
        let map = state.child_parent_data.borrow();
        let data = map.get(&key)?.as_ref()?;
        data.has_weight()
            .then(|| FlexParentData::new(data.weight, data.fill))
    }

    #[inline]
    pub(super) fn parent_data_in(&self, state: &UiThreadState, key: PartsIndex) -> ParentData {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return ParentData::default();
        }
        state
            .child_parent_data
            .borrow()
            .get(&key)
            .and_then(SharedParentData::as_ref)
            .cloned()
            .unwrap_or_default()
    }

    #[inline]
    pub(super) fn is_window_popup_layer_in(&self, state: &UiThreadState, key: PartsIndex) -> bool {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return false;
        }
        state
            .child_parent_data
            .borrow()
            .get(&key)
            .and_then(SharedParentData::as_ref)
            .and_then(|data| data.layout_data.as_deref())
            .is_some_and(|layout_data| {
                let layout_data: &dyn std::any::Any = layout_data;
                layout_data.is::<crate::modifier::WindowPopupLayer>()
            })
    }

    #[inline]
    pub(super) fn parent_data_record(
        &self,
        key: PartsIndex,
    ) -> super::layout_runtime_state::ParentDataRecord {
        super::layout_runtime_state::ParentDataRecord {
            bound_frame: self.flag(FLAG_BOUND_FRAME),
            bound_key: self.flag(FLAG_HAS_PARENT_DATA).then_some(key),
        }
    }

    fn set_parent_data_in(
        &self,
        state: &UiThreadState,
        key: PartsIndex,
        data: &SharedParentData,
    ) -> Option<SharedParentData> {
        if data.is_some() {
            let replaced = state
                .child_parent_data
                .borrow_mut()
                .insert(key, data.clone());
            self.set_flag(FLAG_HAS_PARENT_DATA, true);
            replaced
        } else {
            self.clear_parent_data_in(state, key)
        }
    }

    fn clear_parent_data_in(
        &self,
        state: &UiThreadState,
        key: PartsIndex,
    ) -> Option<SharedParentData> {
        if self.flag(FLAG_HAS_PARENT_DATA) {
            let removed = state.child_parent_data.borrow_mut().remove(&key);
            self.set_flag(FLAG_HAS_PARENT_DATA, false);
            removed
        } else {
            None
        }
    }

    // Updates the bound parent's rare count of children with nonzero z-index.
    // Clears `FLAG_COUNTED_Z_INDEX` first so a child's z contribution is
    // removed at most once, and touches `z_index_child_counts` only when the
    // bound parent handle is still live.
    fn note_z_index_in(&self, state: &UiThreadState, slab: &PartsSlab, z: ChildZIndex) {
        let has_z_index = matches!(z, ChildZIndex::NonZero);
        let before = self.flag(FLAG_COUNTED_Z_INDEX);
        if before == has_z_index {
            return;
        }
        self.set_flag(FLAG_COUNTED_Z_INDEX, has_z_index);
        let Some(parent_handle) = self.parent.get() else {
            return;
        };
        let Some(parent_slot) = slab.live_slot(parent_handle) else {
            return;
        };
        let parent_key = parent_handle.index();
        let mut counts = state.z_index_child_counts.borrow_mut();
        if has_z_index {
            let entry = counts.entry(parent_key).or_insert(0);
            *entry += 1;
            if *entry == 1 {
                parent_slot
                    .parts
                    .layout_state()
                    .set_places_children_with_z_index(true);
            }
        } else {
            decrement_parent_z_index_count(&mut counts, parent_key, parent_slot);
        }
    }

    fn note_z_index(&self, slab: &PartsSlab, z: ChildZIndex) {
        if self.flag(FLAG_COUNTED_Z_INDEX) == matches!(z, ChildZIndex::NonZero) {
            return;
        }
        thread_state::with(|state| self.note_z_index_in(state, slab, z));
    }

    // Takes the record from the parent that holds it, returning any removed
    // `SharedParentData` so the caller drops it outside slab/map borrows.
    pub(crate) fn release_taking_parent_data(
        &self,
        key: PartsIndex,
        slab: &PartsSlab,
    ) -> Option<SharedParentData> {
        thread_state::with(|state| self.release_taking_parent_data_in(key, state, slab))
    }

    fn release_taking_parent_data_in(
        &self,
        key: PartsIndex,
        state: &UiThreadState,
        slab: &PartsSlab,
    ) -> Option<SharedParentData> {
        self.note_z_index_in(state, slab, ChildZIndex::Zero);
        let removed_pd = self.clear_parent_data_in(state, key);
        if self.flag(FLAG_HAS_SUBCOMPOSE_SLOT) {
            state.child_subcompose_slots.borrow_mut().remove(&key);
            self.set_flag(FLAG_HAS_SUBCOMPOSE_SLOT, false);
        }
        self.parent.set(None);
        self.revision_and_flags.set(
            (self.revision_and_flags.get() & (REVISION_MASK | FLAG_LAYOUT_NODE))
                | FLAG_FORCE_REMEASURE,
        );
        removed_pd
    }

    // Reclaim-safe teardown: returns `None` if a needed sparse map is
    // currently borrowed (so the slab defers slot reuse), or `Some(removed_pd)`
    // once all map entries and z-index accounting are cleared and the record
    // is reset to `Default`.
    pub(crate) fn try_start_over_for_reclaim(
        &self,
        key: PartsIndex,
        state: &UiThreadState,
        slab: &PartsSlab,
    ) -> Option<Option<SharedParentData>> {
        if self.flag(FLAG_COUNTED_Z_INDEX) {
            if let Some(parent_handle) = self.parent.get()
                && let Some(parent_slot) = slab.live_slot(parent_handle)
            {
                let Ok(mut counts) = state.z_index_child_counts.try_borrow_mut() else {
                    return None;
                };
                decrement_parent_z_index_count(&mut counts, parent_handle.index(), parent_slot);
            }
            self.set_flag(FLAG_COUNTED_Z_INDEX, false);
        }
        let mut removed_pd = None;
        if self.flag(FLAG_HAS_PARENT_DATA) {
            let Ok(mut map) = state.child_parent_data.try_borrow_mut() else {
                return None;
            };
            removed_pd = map.remove(&key);
            self.set_flag(FLAG_HAS_PARENT_DATA, false);
        }
        if self.flag(FLAG_HAS_SUBCOMPOSE_SLOT) {
            let Ok(mut map) = state.child_subcompose_slots.try_borrow_mut() else {
                drop(removed_pd);
                return None;
            };
            map.remove(&key);
            self.set_flag(FLAG_HAS_SUBCOMPOSE_SLOT, false);
        }
        self.parent.set(None);
        self.node_id.set(None);
        self.revision_and_flags.set(FLAG_FORCE_REMEASURE);
        Some(removed_pd)
    }

    #[inline]
    fn activate_child_cache(parts: &LayoutParts, dirty: bool, pass: &LayoutBuilderState) -> bool {
        let child_epoch = parts.cache().epoch();
        let stale = dirty
            || (pass.cache_floor != 0
                && (child_epoch == 0
                    || child_epoch.wrapping_sub(pass.cache_floor) >= (1u32 << 31)));
        let cache_epoch = if stale { pass.cache_epoch } else { child_epoch };
        parts.activate_cache(cache_epoch);
        stale
    }

    // `measures` tells whether the pass measures the record's parent.
    fn bind_cache(
        &self,
        parts: &LayoutParts,
        (dirty, descendant_dirty): (bool, bool),
        measures: bool,
        pass: &LayoutBuilderState,
    ) {
        let stale = Self::activate_child_cache(parts, dirty, pass);
        let mut bits = self.revision_and_flags.get();
        if stale || descendant_dirty {
            bits |= FLAG_FORCE_REMEASURE;
        } else {
            bits &= !FLAG_FORCE_REMEASURE;
        }
        if measures {
            bits = (bits | FLAG_PASS_MEASURES)
                & !(FLAG_MEASURED_THIS_PASS | FLAG_HAS_MEASURED_CONSTRAINTS | FLAG_READ_INTRINSICS);
        } else {
            bits &= !FLAG_PASS_MEASURES;
        }
        self.revision_and_flags.set(bits);
    }
}

// A child as its parent's measure reaches it: the child's parts, with the
// parent's record of the child in them.
#[expect(
    clippy::multiple_inherent_impl,
    reason = "what a parent does with a child's parts, beside its record"
)]
impl LayoutParts {
    // Binds the child `child_id` (at `child_key`) for a pass of `parent`.
    pub(super) fn bind_child(
        &self,
        (child_id, child_key): (NodeId, PartsIndex),
        binding: &LayoutChildBinding,
        (parent, pass): (PartsHandle, ChildPass),
        builder: &LayoutBuilderState,
        (state, slab): (&UiThreadState, &PartsSlab),
        dropped_data: &mut SmallVec<[SharedParentData; 2]>,
    ) {
        let record = self.record();
        let measures = pass.measures();
        let cache = self.cache();
        let dirt = cache.dirt();
        let dirty = dirt.measure || dirt.layout;
        let descendant_dirty = dirt.descendant.layout;
        if record.revision_and_flags.get() == FLAG_FORCE_REMEASURE {
            record.parent.set(Some(parent));
            record.node_id.set(Some(child_id));
            let stale = LayoutChildMeasureState::activate_child_cache(self, dirty, builder);
            let mut bits = (cache.revision() & REVISION_MASK) | FLAG_BOUND_FRAME;
            if stale || descendant_dirty {
                bits |= FLAG_FORCE_REMEASURE;
            }
            if measures {
                bits |= FLAG_PASS_MEASURES;
            }
            if binding.layout_node {
                bits |= FLAG_LAYOUT_NODE;
            }
            record.revision_and_flags.set(bits);
            let z_state = ChildZIndex::of(self.layout_state().z_index(child_key));
            if matches!(z_state, ChildZIndex::NonZero) {
                record.note_z_index_in(state, slab, z_state);
            }
            if binding.parent_data.is_some()
                && let Some(old) = record.set_parent_data_in(state, child_key, &binding.parent_data)
            {
                dropped_data.push(old);
            }
            return;
        }
        if !record.flag(FLAG_BOUND_FRAME) || record.parent() != Some(parent) {
            if record.flag(FLAG_BOUND_FRAME)
                && let Some(old) = record.release_taking_parent_data_in(child_key, state, slab)
            {
                dropped_data.push(old);
            }
            record.parent.set(Some(parent));
            record.set_flag(FLAG_BOUND_FRAME, true);
        }
        record.node_id.set(Some(child_id));
        record.bind_cache(self, (dirty, descendant_dirty), measures, builder);
        record.set_revision(cache.revision());
        record.note_z_index_in(
            state,
            slab,
            ChildZIndex::of(self.layout_state().z_index(child_key)),
        );
        record.set_flag(FLAG_LAYOUT_NODE, binding.layout_node);
        if let Some(old) = record.set_parent_data_in(state, child_key, &binding.parent_data) {
            dropped_data.push(old);
        }
    }

    // Binds the record again to the layout node it holds, for `parent`,
    // without a look at the node, while the node's cache has the revision of
    // the record's last read.
    fn rebind_unchanged(
        &self,
        parent: PartsHandle,
        pass: ChildPass,
        builder: &LayoutBuilderState,
    ) -> bool {
        let record = self.record();
        let cache = self.cache();
        let unchanged = record.is_layout_node()
            && cache.revision() == record.revision()
            && record.parent() == Some(parent);
        if unchanged {
            let dirt = cache.dirt();
            let dirty = dirt.measure || dirt.layout;
            record.bind_cache(
                self,
                (dirty, dirt.descendant.layout),
                pass.measures(),
                builder,
            );
        }
        unchanged
    }

    // The child's layout state, which its parent's measure writes when the
    // child is a layout node: a subcompose node writes its own.
    #[inline]
    pub(super) fn layout_node_state(&self) -> Option<&LayoutCells> {
        self.record().is_layout_node().then(|| self.layout_state())
    }

    // Places the child where its parent's placement says.
    #[inline]
    pub(super) fn place_at(
        &self,
        (parent_id, slab): (NodeId, &PartsSlab),
        (child_id, child_key): (NodeId, PartsIndex),
        position: Point,
        z_index: f32,
        context: &AppContext,
    ) {
        let layout_state = self.layout_state();
        layout_state.place(Some(child_id), position, Some(parent_id), context);
        if layout_state.z_index(child_key).to_bits() != z_index.to_bits() {
            self.record().note_z_index(slab, ChildZIndex::of(z_index));
            layout_state.set_z_index(child_key, Some(child_id), z_index);
        }
    }

    // Counts the child unplaced in this pass: its parent's last measure
    // neither measured nor placed it, so the scene drops what it drew.
    #[inline]
    fn unplace(&self, context: &AppContext) {
        if self.layout_state().is_placed() {
            self.unplace_placed(context);
        }
    }

    // Out of line: a child its parent leaves unmeasured stays so for many
    // passes, and only the first finds it placed.
    #[cold]
    #[inline(never)]
    fn unplace_placed(&self, context: &AppContext) {
        let record = self.record();
        self.layout_state()
            .clear_placed(Some(record.child_id()), context);
    }

    // The intrinsic size of a child that is a layout node, from its
    // modifier chain and measure policy, without measuring it. `None` for
    // another node type, which measures for it.
    pub(super) fn layout_intrinsic(
        &self,
        pass: &Rc<LayoutBuilderState>,
        kind: IntrinsicKind,
    ) -> Option<f32> {
        match pass.layout_node_intrinsic(self.record().child_id(), kind) {
            Ok(value) => value,
            Err(err) => {
                pass.child_error.record(err);
                Some(0.0)
            }
        }
    }

    #[inline]
    pub(super) fn recorded_measured_constraints(&self) -> Option<Constraints> {
        self.record()
            .has_measured_constraints()
            .then(|| self.cache().last_constraints())
    }

    pub(super) fn measure_cached(
        &self,
        pass: &Rc<LayoutBuilderState>,
        constraints: Constraints,
    ) -> Option<MeasuredNode> {
        let record = self.record();
        let measures = record.measures();
        if !record.force_remeasure()
            && let Some(cached) = if measures {
                self.reuse_measurement(constraints)
            } else {
                self.cached_measurement(constraints)
            }
        {
            // A measure clears the placed flag the parent's placement sets
            // again; a child it no longer places then leaves the scene.
            if measures {
                record.set_has_measured_constraints(true);
                if let Some(state) = self.layout_node_state() {
                    state.clear_placed(Some(record.child_id()), &pass.context);
                }
            }
            return Some(cached);
        }
        // The child's own measure does not ask the cache again after this ask
        // missed.
        let query = if record.force_remeasure() {
            CacheQuery::Ask
        } else {
            CacheQuery::Missed
        };
        match pass.measure_node(record.child_id(), constraints, query) {
            Ok(measured) => {
                record.set_force_remeasure(false);
                if measures && !self.cache().has_measurement() {
                    self.store_kept_measurement(constraints);
                }
                record.set_has_measured_constraints(measures);
                Some(measured)
            }
            Err(err) => {
                if measures {
                    record.set_has_measured_constraints(false);
                }
                pass.child_error.record(err);
                None
            }
        }
    }
}

fn decrement_parent_z_index_count(
    counts: &mut cranpose_core::collections::FixedHashMap<PartsIndex, u32>,
    parent_key: PartsIndex,
    parent_slot: &crate::widgets::nodes::PartsSlot,
) {
    if let Some(count) = counts.get_mut(&parent_key) {
        *count = count.saturating_sub(1);
        if *count == 0 {
            counts.remove(&parent_key);
            parent_slot
                .parts
                .layout_state()
                .set_places_children_with_z_index(false);
        }
    }
}
