// A parent's record of each child it measures, and the bind of the
// records to the children before a pass over them.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{NodeId, NodeIdCell};
use cranpose_ui_layout::{Constraints, FlexParentData, ParentData};

use super::{CacheQuery, LayoutBuilderState, LayoutRuntimeState};
use crate::{
    modifier::{Point, SharedParentData, Size},
    render_state::AppContext,
    widgets::nodes::{IntrinsicKind, LayoutCells, LayoutParts, node_pool_limit::KEPT_CHILD_ROOM},
};

mod bind;
mod layout_children;
mod parent_data;
mod placements;

pub(super) use bind::sync_layout_children_into;
use layout_children::ListAddress;
pub(super) use layout_children::{ChildPass, LayoutChildren};
pub(super) use parent_data::DeferredParentDataDrop;
use parent_data::{
    flex_parent_data_entry, insert_parent_data_entry, remove_parent_data_entry,
    replace_parent_data_entry,
};
pub(super) use placements::ChildPlacements;

pub(super) struct LayoutChildBinding<'a> {
    pub(super) parts: &'a Rc<LayoutParts>,
    // Whether the child is a layout node, whose size and placed flag its
    // parent's measure writes: a subcompose node writes its own.
    pub(super) layout_node: bool,
    pub(super) parent_data: SharedParentData,
}

// Where the last measure of its parent left a child.
#[derive(Clone, Copy)]
pub(super) enum InParent {
    // The measure did not reach the child.
    Nowhere,
    Placed,
    // Measured, but given no place.
    AtOrigin,
}

// How fresh a child's measurement cache is for the current layout pass.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ChildFreshness {
    Empty,
    Clean,
    DescendantDirty,
    Stale,
}

// Bit flags packed into the upper bits of `LayoutChildMeasureState::revision_and_flags`.
const REVISION_MASK: u32 = (1 << 16) - 1;
// Above the 15-bit revision of a layout node's cache: the record of a child
// that is no layout node equals no cache, so each sync reads the child's node.
const READ_NODE_REVISION: u32 = 1 << 15;
const FLAGS_SHIFT: u32 = 20;
const FLAG_READ_INTRINSICS_THIS_PASS: u32 = 1 << FLAGS_SHIFT;
// Set when the child's modifiers may have changed its parent data since this
// record last synced it, so parent-data reads check one word in `record`.
const FLAG_PARENT_DATA_DIRTY: u32 = 1 << (FLAGS_SHIFT + 1);
const FLAG_IN_PARENT_ZERO: u32 = 1 << (FLAGS_SHIFT + 2);
const FLAG_LAYOUT_NODE: u32 = 1 << (FLAGS_SHIFT + 3);
const FLAG_READ_INTRINSICS: u32 = 1 << (FLAGS_SHIFT + 5);
const FLAG_MEASURED_THIS_PASS: u32 = 1 << (FLAGS_SHIFT + 6);
const FLAG_HAS_IN_PARENT: u32 = 1 << (FLAGS_SHIFT + 7);
// The parent data gives a Row or Column a filled weight of one and no more,
// which most weights are: its read needs no table.
const FLAG_UNIT_WEIGHT: u32 = 1 << (FLAGS_SHIFT + 8);
const FLAG_HAS_MEASURED_CONSTRAINTS: u32 = 1 << (FLAGS_SHIFT + 9);
const FLAG_HAS_PARENT_DATA: u32 = 1 << (FLAGS_SHIFT + 10);
// A Row or Column reads something of the parent data.
const FLAG_HAS_FLEX_DATA: u32 = 1 << (FLAGS_SHIFT + 11);

const UNIT_WEIGHT: FlexParentData = FlexParentData {
    weight: 1.0,
    fill: true,
    row_alignment: None,
    row_baseline: false,
    column_alignment: None,
};

// A parent's record of one child. It sits in the child's parts, as a node
// has one parent: the parent lists the parts of its children, and reads
// and writes each child's record there.
pub(crate) struct LayoutChildMeasureState {
    // The child, `None` until a parent binds the record.
    node_id: NodeIdCell,
    // Low 20 bits: last bound cache revision; high 12 bits: `FLAG_*`.
    // Rare `SharedParentData` lives in `UiThreadState` gated by
    // `FLAG_HAS_PARENT_DATA`.
    revision_and_flags: Cell<u32>,
    // The children list of the parent that bound the record last, which
    // releases the record before it goes.
    holder: Cell<Option<ListAddress>>,
}

const _: () = assert!(
    size_of::<LayoutChildMeasureState>() <= 16,
    "LayoutChildMeasureState stays at most 16 B"
);

impl Drop for LayoutChildMeasureState {
    fn drop(&mut self) {
        if self.flag(FLAG_HAS_PARENT_DATA) {
            let key = self.table_key();
            let mut removed_pd = None;
            let _: Option<()> = crate::thread_state::try_with(|state| {
                if let Ok(mut map) = state.child_parent_data.try_borrow_mut() {
                    removed_pd = map.remove(&key);
                }
            });
            drop(removed_pd);
        }
    }
}

impl Default for LayoutChildMeasureState {
    fn default() -> Self {
        Self {
            node_id: NodeIdCell::new(None),
            revision_and_flags: Cell::new(FLAG_PARENT_DATA_DIRTY),
            holder: Cell::new(None),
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
    pub(super) fn is_layout_node(&self) -> bool {
        self.flag(FLAG_LAYOUT_NODE)
    }

    #[inline]
    pub(super) fn read_intrinsics(&self) -> bool {
        self.flag(FLAG_READ_INTRINSICS)
    }

    #[inline]
    pub(super) fn set_read_intrinsics_this_pass(&self) {
        self.revision_and_flags
            .set(self.revision_and_flags.get() | FLAG_READ_INTRINSICS_THIS_PASS);
    }

    #[inline]
    pub(super) fn clear_pass_flags(&self) {
        self.revision_and_flags.set(
            self.revision_and_flags.get()
                & !(FLAG_MEASURED_THIS_PASS | FLAG_READ_INTRINSICS_THIS_PASS),
        );
    }

    #[inline]
    pub(super) fn parent_data_dirty(&self) -> bool {
        self.flag(FLAG_PARENT_DATA_DIRTY)
    }

    #[inline]
    pub(crate) fn mark_parent_data_dirty(&self) {
        self.revision_and_flags
            .set(self.revision_and_flags.get() | FLAG_PARENT_DATA_DIRTY);
    }

    #[inline]
    pub(super) fn mark_parent_data_synced(&self, revision: u32) {
        let kept = self.revision_and_flags.get() & !(REVISION_MASK | FLAG_PARENT_DATA_DIRTY);
        self.revision_and_flags
            .set(kept | (revision & REVISION_MASK));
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

    // Ends the measure of the parent for the child, which stands at
    // `in_parent` from here on.
    #[inline]
    pub(super) fn settle(&self, in_parent: InParent) {
        let current = self.revision_and_flags.get();
        let read_intrinsics = if (current & FLAG_READ_INTRINSICS_THIS_PASS) != 0 {
            FLAG_READ_INTRINSICS
        } else {
            0
        };
        let (in_parent_bits, clear_constraints) = match in_parent {
            InParent::Nowhere => (0, FLAG_HAS_MEASURED_CONSTRAINTS),
            InParent::Placed => (FLAG_HAS_IN_PARENT, 0),
            InParent::AtOrigin => (FLAG_HAS_IN_PARENT | FLAG_IN_PARENT_ZERO, 0),
        };
        let kept = current
            & !(FLAG_MEASURED_THIS_PASS
                | FLAG_READ_INTRINSICS_THIS_PASS
                | FLAG_READ_INTRINSICS
                | FLAG_HAS_IN_PARENT
                | FLAG_IN_PARENT_ZERO
                | clear_constraints);
        self.revision_and_flags
            .set(kept | in_parent_bits | read_intrinsics);
    }

    // The child the record is of.
    pub(super) fn child_id(&self) -> NodeId {
        self.node_id.get().unwrap_or_default()
    }

    // Whether `policy` reads a change from the parent data of the record's
    // last bind to `data`. A record no parent holds reads it as changed.
    #[inline]
    fn table_key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    #[inline]
    pub(super) fn try_flex_parent_data(&self) -> Option<FlexParentData> {
        let bits = self.revision_and_flags.get();
        if (bits & (FLAG_HAS_FLEX_DATA | FLAG_PARENT_DATA_DIRTY)) == 0 {
            return Some(FlexParentData::default());
        }
        if (bits & FLAG_PARENT_DATA_DIRTY) != 0 {
            return None;
        }
        if (bits & FLAG_UNIT_WEIGHT) != 0 {
            return Some(UNIT_WEIGHT);
        }
        Some(flex_parent_data_entry(self.table_key()))
    }

    #[inline]
    pub(super) fn flex_parent_data(&self) -> FlexParentData {
        let bits = self.revision_and_flags.get();
        if (bits & FLAG_HAS_FLEX_DATA) == 0 {
            return FlexParentData::default();
        }
        if (bits & FLAG_UNIT_WEIGHT) != 0 {
            return UNIT_WEIGHT;
        }
        flex_parent_data_entry(self.table_key())
    }

    #[inline]
    pub(super) fn try_parent_data(&self) -> Option<ParentData> {
        let bits = self.revision_and_flags.get();
        if (bits & (FLAG_HAS_PARENT_DATA | FLAG_PARENT_DATA_DIRTY)) == 0 {
            return Some(ParentData::default());
        }
        if (bits & FLAG_PARENT_DATA_DIRTY) != 0 {
            return None;
        }
        Some(self.read_parent_data_entry())
    }

    #[inline]
    pub(super) fn parent_data(&self) -> ParentData {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return ParentData::default();
        }
        self.read_parent_data_entry()
    }

    #[cold]
    #[inline(never)]
    fn read_parent_data_entry(&self) -> ParentData {
        let key = self.table_key();
        crate::thread_state::with(|state| {
            state
                .child_parent_data
                .borrow()
                .get(&key)
                .and_then(SharedParentData::as_ref)
                .cloned()
                .unwrap_or_default()
        })
    }

    #[inline]
    pub(super) fn try_is_window_popup_layer(&self) -> Option<bool> {
        let bits = self.revision_and_flags.get();
        if (bits & (FLAG_HAS_PARENT_DATA | FLAG_PARENT_DATA_DIRTY)) == 0 {
            return Some(false);
        }
        if (bits & FLAG_PARENT_DATA_DIRTY) != 0 {
            return None;
        }
        Some(self.read_window_popup_layer())
    }

    #[inline]
    pub(super) fn is_window_popup_layer(&self) -> bool {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return false;
        }
        self.read_window_popup_layer()
    }

    #[cold]
    #[inline(never)]
    fn read_window_popup_layer(&self) -> bool {
        let key = self.table_key();
        crate::thread_state::with(|state| {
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
        })
    }

    #[inline]
    pub(super) fn parent_data_record(&self) -> super::layout_runtime_state::ParentDataRecord {
        super::layout_runtime_state::ParentDataRecord {
            bound: self.holder.get().is_some(),
            bound_key: self.flag(FLAG_HAS_PARENT_DATA).then(|| self.table_key()),
        }
    }

    #[inline]
    pub(super) fn set_parent_data(&self, data: SharedParentData) -> Option<SharedParentData> {
        let Some(parent_data) = data.as_ref() else {
            return self.clear_parent_data();
        };
        let flex_data = FlexParentData::from(parent_data);
        let bits = self.revision_and_flags.get();
        let had_entry = (bits & FLAG_HAS_PARENT_DATA) != 0;
        let next_flags = FLAG_HAS_PARENT_DATA
            | if flex_data != FlexParentData::default() {
                FLAG_HAS_FLEX_DATA
            } else {
                0
            }
            | if flex_data == UNIT_WEIGHT {
                FLAG_UNIT_WEIGHT
            } else {
                0
            };
        self.revision_and_flags
            .set((bits & !(FLAG_HAS_FLEX_DATA | FLAG_UNIT_WEIGHT)) | next_flags);
        let key = self.table_key();
        if !had_entry {
            insert_parent_data_entry(key, data);
            return None;
        }
        replace_parent_data_entry(key, data)
    }

    #[inline]
    fn clear_parent_data(&self) -> Option<SharedParentData> {
        if self.flag(FLAG_HAS_PARENT_DATA) {
            self.set_flag(
                FLAG_HAS_PARENT_DATA | FLAG_HAS_FLEX_DATA | FLAG_UNIT_WEIGHT,
                false,
            );
            remove_parent_data_entry(self.table_key())
        } else {
            None
        }
    }

    // Takes the record from the list at `holder`, if it names that one.
    #[inline]
    fn release_from(&self, holder: ListAddress) -> Option<SharedParentData> {
        if self.holder.get() == Some(holder) {
            self.release_taking_parent_data()
        } else {
            None
        }
    }

    // Takes the record from the parent that holds it: the record starts over.
    #[inline(never)]
    fn release_taking_parent_data(&self) -> Option<SharedParentData> {
        let removed = self.clear_parent_data();
        self.holder.set(None);
        self.revision_and_flags.set(
            (self.revision_and_flags.get() & (REVISION_MASK | FLAG_LAYOUT_NODE))
                | FLAG_PARENT_DATA_DIRTY,
        );
        removed
    }

    // Takes the record from its parent, as its node leaves the tree, and
    // makes it the record of a node no parent bound yet.
    pub(crate) fn start_over(&self) {
        if self.revision_and_flags.get() == FLAG_PARENT_DATA_DIRTY && self.holder.get().is_none() {
            self.node_id.set(None);
            return;
        }
        drop(self.release_taking_parent_data());
        self.node_id.set(None);
        self.revision_and_flags.set(FLAG_PARENT_DATA_DIRTY);
    }
}

// A child as its parent's measure reaches it: the child's parts, with the
// parent's record of the child in them.
#[expect(
    clippy::multiple_inherent_impl,
    reason = "what a parent does with a child's parts, beside its record"
)]
impl LayoutParts {
    // Binds the child `child_id`, whose parts these are, for the parent whose
    // list is at `holder`. A record another parent held leaves that parent
    // first.
    fn bind_child(
        &self,
        (child_id, holder): (NodeId, ListAddress),
        binding: LayoutChildBinding<'_>,
        dropped_data: &mut DeferredParentDataDrop,
    ) {
        let record = self.record();
        if record.holder.get().is_some_and(|held| held != holder)
            && let Some(old) = record.release_taking_parent_data()
        {
            dropped_data.defer(old);
        }
        record.holder.set(Some(holder));
        record.node_id.set(Some(child_id));
        let flags = record.revision_and_flags.get()
            & !(REVISION_MASK | FLAG_LAYOUT_NODE | FLAG_PARENT_DATA_DIRTY);
        let node = if binding.layout_node {
            FLAG_LAYOUT_NODE
        } else {
            READ_NODE_REVISION
        };
        record
            .revision_and_flags
            .set(flags | node | self.cache().revision());
        if let Some(old) = record.set_parent_data(binding.parent_data) {
            dropped_data.defer(old);
        }
    }

    // Whether this child's record still matches `child_id` under `holder` with
    // up-to-date parent data.
    #[inline]
    fn is_still_bound(&self, (child_id, holder): (NodeId, ListAddress)) -> bool {
        let record = self.record();
        let bits = record.revision_and_flags.get();
        (bits & (REVISION_MASK | FLAG_PARENT_DATA_DIRTY)) == self.cache().revision()
            && record.holder.get() == Some(holder)
            && record.node_id.get() == Some(child_id)
    }

    // Classifies how fresh the child's cache is for `pass`.
    #[inline]
    pub(super) fn child_freshness(&self, pass: &LayoutBuilderState) -> ChildFreshness {
        let cache = self.cache();
        if cache.is_plain_empty() {
            cache.set_epoch(pass.cache_epoch);
            return ChildFreshness::Empty;
        }
        let child_epoch = cache.epoch();
        if cache.has_self_dirt()
            || (pass.cache_floor != 0
                && (child_epoch == 0 || child_epoch.wrapping_sub(pass.cache_floor) >= (1u32 << 31)))
        {
            return ChildFreshness::Stale;
        }
        if cache.has_descendant_layout_dirt() {
            ChildFreshness::DescendantDirty
        } else {
            ChildFreshness::Clean
        }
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
        parent_id: NodeId,
        child_id: NodeId,
        position: Point,
        z_index: f32,
        context: &AppContext,
    ) {
        let layout_state = self.layout_state();
        layout_state.place(Some(child_id), position, Some(parent_id), context);
        if layout_state.z_index().to_bits() != z_index.to_bits() {
            layout_state.set_z_index(Some(child_id), z_index);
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
        let record = self.record();
        let result = if record.is_layout_node() && self.cache().is_direct_ready() {
            pass.layout_parts_intrinsic(self, kind).map(Some)
        } else {
            pass.layout_node_intrinsic(record.child_id(), kind)
        };
        match result {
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
        self: &Rc<Self>,
        pass: &Rc<LayoutBuilderState>,
        pass_kind: ChildPass,
        constraints: Constraints,
    ) -> Option<Size> {
        let record = self.record();
        let measures = pass_kind == ChildPass::Measure;
        let freshness = self.child_freshness(pass);
        if freshness == ChildFreshness::Clean {
            if !measures {
                if let Some(cached) = self.cached_measurement(constraints) {
                    return Some(cached.size);
                }
            } else if self.reuse_measurement(constraints) {
                record.set_has_measured_constraints(true);
                return Some(self.seen_size());
            }
        }
        let child_id = record.child_id();
        let result = if record.is_layout_node()
            && self.cache().is_direct_ready()
            && pass.measure_telemetry.is_none()
        {
            match freshness {
                ChildFreshness::Empty => {
                    pass.measure_changed_layout_parts(child_id, self, constraints)
                }
                ChildFreshness::Clean | ChildFreshness::Stale => {
                    self.cache().prepare_measure(pass.cache_epoch);
                    pass.measure_changed_layout_parts(child_id, self, constraints)
                }
                ChildFreshness::DescendantDirty => {
                    pass.measure_layout_parts(child_id, self, constraints, CacheQuery::Ask)
                }
            }
        } else {
            if freshness == ChildFreshness::Stale {
                self.activate_cache(pass.cache_epoch);
            }
            // The child's own measure does not ask the cache again after this ask
            // missed.
            let query = if freshness == ChildFreshness::Clean {
                CacheQuery::Missed
            } else {
                CacheQuery::Ask
            };
            pass.measure_node(child_id, constraints, query)
        };
        match result {
            Ok(measured) => {
                if measures && !self.cache().has_measurement() {
                    self.store_kept_measurement(constraints);
                }
                record.set_has_measured_constraints(measures);
                Some(measured.size)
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

#[expect(
    clippy::multiple_inherent_impl,
    reason = "a node's children records in their file"
)]
impl LayoutRuntimeState {
    pub(super) fn child_states(&self) -> &[Rc<LayoutParts>] {
        self.children
            .as_deref()
            .map_or(&[], LayoutChildren::as_slice)
    }

    // The children's list for a pass over `count` children. A node with no
    // children holds no list: one that took the shell of a parent lets its
    // list go.
    fn children_for_pass(
        &mut self,
        count: usize,
        dropped_data: &mut DeferredParentDataDrop,
    ) -> Option<&mut LayoutChildren> {
        if count == 0 {
            if let Some(mut children) = self.children.take() {
                children.truncate(0, dropped_data);
            }
            return None;
        }
        Some(
            self.children
                .get_or_insert_with(|| LayoutChildren::with_capacity(count)),
        )
    }

    // Lets go of every child, as the node leaves the tree: the list keeps
    // its room for up to `KEPT_CHILD_ROOM` children.
    pub(super) fn release_children(&mut self) {
        if let Some(children) = &mut self.children {
            children.release_all(KEPT_CHILD_ROOM);
        }
    }

    // Places the children where the last measure put them and notes that in
    // each child's record. A child that the measure did not place leaves the
    // screen.
    pub(super) fn settle_children(
        &self,
        (parent_id, parent_parts): (NodeId, &LayoutParts),
        pass: &LayoutBuilderState,
        mut placements: ChildPlacements<'_>,
    ) {
        let context = &pass.context;
        let mut z_index_bits = 0;
        for child in self.child_states() {
            let record = child.record();
            let offset = if record.measured_this_pass() {
                child.cache().held_offset()
            } else {
                child.unplace(context);
                None
            };
            let Some(offset) = offset else {
                record.settle(InParent::Nowhere);
                continue;
            };
            let child_id = record.child_id();
            let Some(placement) = placements.of(child_id) else {
                child.unplace(context);
                record.settle(InParent::AtOrigin);
                continue;
            };
            let position = Point {
                x: placement.x + offset.x,
                y: placement.y + offset.y,
            };
            child.place_at(parent_id, child_id, position, placement.z_index, context);
            z_index_bits |= placement.z_index.to_bits();
            record.settle(InParent::Placed);
        }
        // Without the sign: a child at -0.0 stands at 0.0.
        parent_parts
            .layout_state()
            .set_places_children_with_z_index(z_index_bits << 1 != 0);
    }
}
