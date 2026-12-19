// A parent's record of each child it measures, and the bind of the
// records to the children before a pass over them.

use std::{
    cell::{Cell, Ref, RefCell},
    rc::{Rc, Weak},
};

use cranpose_core::{MemoryApplier, Node, NodeError, NodeId, NodeIdCell};
use cranpose_ui_layout::{Constraints, FlexParentData, ParentData, Placement};
use smallvec::SmallVec;

use super::{
    CacheQuery, LayoutBuilderState, LayoutRuntimeState, MeasuredNode,
    layout_child_measurable::LayoutChildMeasurable, layout_runtime_state::ChildStatesRef,
};
use crate::{
    modifier::{Point, SharedParentData},
    render_state::AppContext,
    subcompose_layout::{SubcomposeLayoutNode, SubcomposeSlot},
    widgets::nodes::{
        IntrinsicKind, LayoutCells, LayoutNode, LayoutParts, node_pool_limit::KEPT_CHILD_ROOM,
    },
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the bind of a parent's child records in their file"
)]
impl LayoutBuilderState {
    pub(super) fn bind_layout_children(
        self: &Rc<Self>,
        applier: &mut MemoryApplier,
        (node_id, parts): (NodeId, &Rc<LayoutParts>),
        child_ids: &[NodeId],
        pass: ChildPass,
    ) -> Result<(), NodeError> {
        let mut runtime_state = parts.runtime_state().borrow_mut();
        let Some(children) = runtime_state.bind_children(self, node_id, pass, child_ids.len())
        else {
            return Ok(());
        };
        let mut list = children.list.borrow_mut();
        let mut bound = 0;
        for &child_id in child_ids {
            if self.bind_layout_child(applier, (children, parts), &mut list, bound, child_id)? {
                bound += 1;
            }
        }
        LayoutChildren::truncate_list(children, &mut list, bound);
        Ok(())
    }

    fn bind_layout_child(
        &self,
        applier: &mut MemoryApplier,
        (children, parent_parts): (&Rc<LayoutChildren>, &Rc<LayoutParts>),
        list: &mut SmallVec<[LayoutChildMeasurable; 2]>,
        position: usize,
        child_id: NodeId,
    ) -> Result<bool, NodeError> {
        if LayoutChildren::rebind_unchanged(children, list, position, child_id, self) {
            return Ok(true);
        }
        let bound = applier.with_node::<LayoutNode, _>(child_id, |child| {
            LayoutChildren::bind(
                (children, parent_parts),
                list,
                (position, child_id),
                LayoutChildBinding {
                    parts: child.layout_parts(),
                    layout_node: true,
                    parent_data: child.parent_data(),
                    dirty: child.needs_layout() || child.needs_measure(),
                    descendant_dirty: Node::descendant_needs_layout(child),
                },
                self,
            );
        });
        match bound {
            Ok(()) => Ok(true),
            Err(NodeError::TypeMismatch { .. }) => {
                match applier.with_node::<SubcomposeLayoutNode, _>(child_id, |child| {
                    LayoutChildren::bind(
                        (children, parent_parts),
                        list,
                        (position, child_id),
                        LayoutChildBinding {
                            parts: child.layout_parts(),
                            layout_node: false,
                            parent_data: child.parent_data(),
                            dirty: child.needs_layout() || child.needs_measure(),
                            descendant_dirty: Node::descendant_needs_layout(child),
                        },
                        self,
                    );
                }) {
                    Ok(()) => Ok(true),
                    Err(NodeError::TypeMismatch { .. } | NodeError::Missing { .. }) => Ok(false),
                    Err(err) => Err(err),
                }
            }
            Err(NodeError::Missing { .. }) => Ok(false),
            Err(err) => Err(err),
        }
    }
}

mod layout_child_frame;
mod placements;

use layout_child_frame::PlacedZIndexChange;
pub(super) use layout_child_frame::{ChildPass, LayoutChildFrame};
pub(super) use placements::{index_placements, inherited_alignment_lines, placement_for_child};

pub(super) struct LayoutChildBinding<'a> {
    pub(super) parts: &'a Rc<LayoutParts>,
    // Whether the child is a layout node, whose size and placed flag its
    // parent's measure writes: a subcompose node writes its own.
    pub(super) layout_node: bool,
    pub(super) parent_data: SharedParentData,
    // The child's own layout or measure is dirty.
    pub(super) dirty: bool,
    // Only nodes below the child are dirty.
    pub(super) descendant_dirty: bool,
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
// has one parent: the parent lists the parts of its children, and reads
// and writes each child's record there.
pub(crate) struct LayoutChildMeasureState {
    // The child, `None` until a parent binds the record.
    node_id: NodeIdCell,
    // Low 20 bits: last bound cache revision; high 12 bits: `FLAG_*`.
    // Rare `SharedParentData` and `SubcomposeSlot` live in `UiThreadState`
    // gated by `FLAG_HAS_PARENT_DATA` and `FLAG_HAS_SUBCOMPOSE_SLOT`.
    revision_and_flags: Cell<u32>,
    // The children list and frame of the parent that bound the record last,
    // held weak so parent and child records form no cycle.
    frame: Cell<Option<Weak<LayoutChildren>>>,
}

const _: () = assert!(
    size_of::<LayoutChildMeasureState>() <= 16,
    "LayoutChildMeasureState stays at most 16 B"
);

impl Drop for LayoutChildMeasureState {
    fn drop(&mut self) {
        let has_pd = self.flag(FLAG_HAS_PARENT_DATA);
        let has_slot = self.flag(FLAG_HAS_SUBCOMPOSE_SLOT);
        if has_pd || has_slot {
            let key = self.table_key();
            let _: Option<()> = crate::thread_state::try_with(|state| {
                if has_pd && let Ok(mut map) = state.child_parent_data.try_borrow_mut() {
                    map.remove(&key);
                }
                if has_slot && let Ok(mut map) = state.child_subcompose_slots.try_borrow_mut() {
                    map.remove(&key);
                }
            });
        }
    }
}

impl Default for LayoutChildMeasureState {
    fn default() -> Self {
        Self {
            node_id: NodeIdCell::new(None),
            revision_and_flags: Cell::new(FLAG_FORCE_REMEASURE),
            frame: Cell::new(None),
        }
    }
}

// Runs `read` on what `cell` holds and puts it back. `read` must not reach
// the same cell again.
#[inline]
pub(super) fn read_cell<T, R>(cell: &Cell<Option<T>>, read: impl FnOnce(&Option<T>) -> R) -> R {
    let value = cell.take();
    let result = read(&value);
    std::mem::forget(cell.replace(value));
    result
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
    pub(super) fn subcompose_slot(&self) -> Option<SubcomposeSlot> {
        self.flag(FLAG_HAS_SUBCOMPOSE_SLOT).then(|| {
            let key = self.table_key();
            crate::thread_state::with(|s| s.child_subcompose_slots.borrow().get(&key).copied())
        })?
    }

    pub(super) fn set_subcompose_slot(&self, slot: Option<SubcomposeSlot>) {
        let Some(slot) = slot else {
            self.clear_subcompose_slot();
            return;
        };
        let key = self.table_key();
        crate::thread_state::with(|s| s.child_subcompose_slots.borrow_mut().insert(key, slot));
        self.set_flag(FLAG_HAS_SUBCOMPOSE_SLOT, true);
    }

    fn clear_subcompose_slot(&self) {
        if self.flag(FLAG_HAS_SUBCOMPOSE_SLOT) {
            let key = self.table_key();
            crate::thread_state::with(|s| s.child_subcompose_slots.borrow_mut().remove(&key));
            self.set_flag(FLAG_HAS_SUBCOMPOSE_SLOT, false);
        }
    }

    #[inline]
    pub(super) fn is_layout_node(&self) -> bool {
        self.flag(FLAG_LAYOUT_NODE)
    }

    #[inline]
    pub(super) fn has_parent_data(&self) -> bool {
        self.flag(FLAG_HAS_PARENT_DATA)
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

    // Whether `children`'s parent holds the record.
    fn is_of(&self, children: &Rc<LayoutChildren>) -> bool {
        self.is_of_ptr(Rc::as_ptr(children))
    }

    fn is_of_ptr(&self, children: *const LayoutChildren) -> bool {
        read_cell(&self.frame, |held| {
            held.as_ref()
                .is_some_and(|weak| std::ptr::eq(weak.as_ptr(), children))
        })
    }

    // Runs `read` on the parent's frame while the parent is still alive.
    fn with_frame<R>(&self, read: impl FnOnce(&LayoutChildFrame) -> R) -> Option<R> {
        read_cell(&self.frame, |frame| {
            let children = frame.as_ref()?.upgrade()?;
            Some(read(&children.frame))
        })
    }

    // Whether the pass that binds the record measures its parent.
    #[inline]
    pub(super) fn measures(&self) -> bool {
        self.flag(FLAG_PASS_MEASURES)
    }

    // The builder of the pass the record's parent is bound to.
    pub(super) fn builder(&self) -> Option<Rc<LayoutBuilderState>> {
        self.with_frame(LayoutChildFrame::builder).flatten()
    }

    // Runs `read` on the builder of the pass the record's parent is bound
    // to; `None` while it is bound to none.
    pub(super) fn with_builder<R>(&self, read: impl FnOnce(&LayoutBuilderState) -> R) -> Option<R> {
        let builder = self.builder()?;
        Some(read(&builder))
    }

    fn record_error(&self, err: NodeError) {
        self.with_frame(|frame| frame.record_error(err));
    }

    // Whether `policy` reads a change from the parent data of the record's
    // last bind to `data`. A record no parent holds reads it as changed.
    #[inline]
    fn table_key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    #[inline]
    pub(super) fn flex_parent_data(&self) -> Option<FlexParentData> {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return None;
        }
        let key = self.table_key();
        crate::thread_state::with(|state| {
            let map = state.child_parent_data.borrow();
            let data = map.get(&key)?.as_ref()?;
            data.has_weight()
                .then(|| FlexParentData::new(data.weight, data.fill))
        })
    }

    #[inline]
    pub(super) fn parent_data(&self) -> ParentData {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return ParentData::default();
        }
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
    pub(super) fn is_window_popup_layer(&self) -> bool {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return false;
        }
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
            bound_frame: self.flag(FLAG_BOUND_FRAME),
            bound_key: self.flag(FLAG_HAS_PARENT_DATA).then(|| self.table_key()),
        }
    }

    fn set_parent_data(&self, data: &SharedParentData) {
        if data.is_some() {
            let key = self.table_key();
            crate::thread_state::with(|s| {
                s.child_parent_data.borrow_mut().insert(key, data.clone())
            });
            self.set_flag(FLAG_HAS_PARENT_DATA, true);
        } else {
            self.clear_parent_data();
        }
    }

    fn clear_parent_data(&self) {
        if self.flag(FLAG_HAS_PARENT_DATA) {
            let key = self.table_key();
            crate::thread_state::with(|s| s.child_parent_data.borrow_mut().remove(&key));
            self.set_flag(FLAG_HAS_PARENT_DATA, false);
        }
    }

    // Notes whether the child has a nonzero z index and updates its parent's
    // count of children placed with a z index.
    fn note_z_index(&self, parent_parts: Option<&Rc<LayoutParts>>, has_z_index: bool) {
        let before = self.flag(FLAG_COUNTED_Z_INDEX);
        if before == has_z_index {
            return;
        }
        self.set_flag(FLAG_COUNTED_Z_INDEX, has_z_index);
        let change = if has_z_index {
            PlacedZIndexChange::Added(parent_parts)
        } else {
            PlacedZIndexChange::Removed
        };
        self.with_frame(|frame| frame.update_placed_z_index(change));
    }

    // Takes the record from the parent that holds it: the child leaves
    // that parent's count of children placed with a z index, and the record
    // starts over.
    fn release(&self) {
        self.note_z_index(None, false);
        self.clear_parent_data();
        self.clear_subcompose_slot();
        self.frame.take();
        self.revision_and_flags.set(
            (self.revision_and_flags.get() & (REVISION_MASK | FLAG_LAYOUT_NODE))
                | FLAG_FORCE_REMEASURE,
        );
    }

    // Takes the record from its parent, as its node leaves the tree, and
    // makes it the record of a node no parent bound yet.
    pub(crate) fn start_over(&self) {
        self.release();
        self.node_id.set(None);
        self.revision_and_flags.set(FLAG_FORCE_REMEASURE);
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
    // Binds the child `child_id`, whose parts these are, for a measure of
    // the parent whose frame is `frame`. A child with only dirty nodes
    // below it keeps its cache: it measures again, but may keep its
    // measurement. A record another parent held leaves that parent first.
    pub(super) fn bind_child(
        &self,
        child_id: NodeId,
        binding: &LayoutChildBinding<'_>,
        (children, parent_parts): (&Rc<LayoutChildren>, Option<&Rc<Self>>),
        pass: &LayoutBuilderState,
    ) {
        let record = self.record();
        let measures = children.frame.measures();
        if record.revision_and_flags.get() == FLAG_FORCE_REMEASURE {
            // Fresh or started-over record: unbound, with no side-table entries.
            record.frame.set(Some(Rc::downgrade(children)));
            record.node_id.set(Some(child_id));
            let stale = LayoutChildMeasureState::activate_child_cache(self, binding.dirty, pass);
            let mut bits = (self.cache().revision() & REVISION_MASK) | FLAG_BOUND_FRAME;
            if stale || binding.descendant_dirty {
                bits |= FLAG_FORCE_REMEASURE;
            }
            if measures {
                bits |= FLAG_PASS_MEASURES;
            }
            if binding.layout_node {
                bits |= FLAG_LAYOUT_NODE;
            }
            record.revision_and_flags.set(bits);
            if self.layout_state().z_index() != 0.0 {
                record.note_z_index(parent_parts, true);
            }
            if binding.parent_data.is_some() {
                record.set_parent_data(&binding.parent_data);
            }
            return;
        }
        if !record.flag(FLAG_BOUND_FRAME) || !record.is_of(children) {
            if record.flag(FLAG_BOUND_FRAME) {
                record.release();
            }
            record.frame.set(Some(Rc::downgrade(children)));
            record.set_flag(FLAG_BOUND_FRAME, true);
        }
        record.node_id.set(Some(child_id));
        let cache = self.cache();
        let dirt = (binding.dirty, binding.descendant_dirty);
        record.bind_cache(self, dirt, measures, pass);
        record.set_revision(cache.revision());
        record.note_z_index(parent_parts, self.layout_state().z_index() != 0.0);
        record.set_flag(FLAG_LAYOUT_NODE, binding.layout_node);
        record.set_parent_data(&binding.parent_data);
    }

    // Binds the record again to the layout node it holds, for the parent
    // whose children list is `children`, without a look at the node, while
    // the node's cache has the revision of the record's last read: the node's
    // parent data is then as the record holds it, and the node's flags sit in
    // its cache. `false` otherwise.
    fn rebind_unchanged(&self, children: &Rc<LayoutChildren>, pass: &LayoutBuilderState) -> bool {
        let record = self.record();
        let cache = self.cache();
        let unchanged = record.is_layout_node()
            && cache.revision() == record.revision()
            && record.is_of(children);
        if unchanged {
            let dirt = cache.dirt();
            let dirty = dirt.measure || dirt.layout;
            record.bind_cache(
                self,
                (dirty, dirt.descendant.layout),
                children.frame.measures(),
                pass,
            );
        }
        unchanged
    }

    // Runs `f` on the child's layout state with the context of the pass it
    // measures in; nothing while it is bound to no pass.
    pub(super) fn with_pass_layout_state(&self, f: impl FnOnce(&LayoutCells, &AppContext)) {
        let record = self.record();
        if !record.is_layout_node() {
            return;
        }
        record.with_builder(|builder| f(self.layout_state(), &builder.context));
    }

    // Places the child where its parent's placement says.
    #[inline]
    pub(super) fn place_at(
        &self,
        (parent_id, parent_parts): (NodeId, &Rc<Self>),
        child_id: NodeId,
        position: Point,
        z_index: f32,
        context: &AppContext,
    ) {
        let layout_state = self.layout_state();
        layout_state.place(Some(child_id), position, Some(parent_id), context);
        if layout_state.z_index().to_bits() != z_index.to_bits() {
            self.record()
                .note_z_index(Some(parent_parts), z_index != 0.0);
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
    pub(super) fn layout_intrinsic(&self, kind: IntrinsicKind) -> Option<f32> {
        let record = self.record();
        let builder = record.builder()?;
        match builder.layout_node_intrinsic(record.child_id(), kind) {
            Ok(value) => value,
            Err(err) => {
                record.record_error(err);
                Some(0.0)
            }
        }
    }

    fn perform_measure(
        &self,
        constraints: Constraints,
        query: CacheQuery,
    ) -> Result<MeasuredNode, NodeError> {
        let record = self.record();
        let builder = record.builder().ok_or_else(|| NodeError::MissingContext {
            id: record.child_id(),
            reason: "layout child applier not configured",
        })?;
        builder.measure_node(record.child_id(), constraints, query)
    }

    #[inline]
    pub(super) fn recorded_measured_constraints(&self) -> Option<Constraints> {
        self.record()
            .has_measured_constraints()
            .then(|| self.cache().last_constraints())
    }

    pub(super) fn measure_cached(&self, constraints: Constraints) -> Option<MeasuredNode> {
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
                self.with_pass_layout_state(|state, context| {
                    state.clear_placed(Some(record.child_id()), context);
                });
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
        match self.perform_measure(constraints, query) {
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
                record.record_error(err);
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
    pub(super) fn child_states(&self) -> ChildStatesRef<'_> {
        ChildStatesRef(
            self.children
                .as_ref()
                .map(|children| Ref::map(children.list.borrow(), |list| list.as_slice())),
        )
    }

    // Binds the children's frame of the node `parent` to `builder` for a
    // pass over `count` children. A node with no children binds nothing and
    // holds no lists: one that took the shell of a parent lets its lists go.
    pub(super) fn bind_children(
        &mut self,
        builder: &Rc<LayoutBuilderState>,
        parent: NodeId,
        pass: ChildPass,
        count: usize,
    ) -> Option<&Rc<LayoutChildren>> {
        if count == 0 {
            if let Some(children) = self.children.take() {
                let mut list = children.list.borrow_mut();
                LayoutChildren::truncate_list(&children, &mut list, 0);
            }
            return None;
        }
        let children = self
            .children
            .get_or_insert_with(|| Rc::new(LayoutChildren::with_capacity(count)));
        children.frame.bind(builder, parent, pass);
        Some(children)
    }

    pub(super) fn unbind_children(&self) {
        if let Some(children) = &self.children {
            children.frame.unbind();
        }
    }

    // Lets go of every child, as the node leaves the tree: the list keeps
    // its room for up to `KEPT_CHILD_ROOM` children.
    pub(super) fn release_children(&mut self) {
        if let Some(children) = &self.children {
            let mut list = children.list.borrow_mut();
            LayoutChildren::truncate_list(children, &mut list, 0);
            if list.capacity() > KEPT_CHILD_ROOM {
                *list = SmallVec::new();
            }
        }
    }

    // Makes the children's frame the frame of a new node, in place: false
    // while a child's record still holds it.
    pub(super) fn restart_child_frame(&self) -> bool {
        self.children.as_ref().is_none_or(|children| {
            let unique = Rc::weak_count(children) == 0;
            if unique {
                children.frame.start_over();
            }
            unique
        })
    }

    // Places the children the last measure measured and notes in each
    // child's record where the measure placed it; a child it did not
    // measure keeps nothing.
    pub(super) fn place_measured_children(
        &self,
        parent: (NodeId, &Rc<LayoutParts>),
        context: &AppContext,
        placements: &[Placement],
        placement_indices: &[usize],
    ) {
        let child_states = self.child_states();
        for (index, child) in child_states.iter().enumerate() {
            let record = child.record();
            if !record.take_measured_this_pass() {
                record.clear_in_parent();
                child.unplace(context);
                continue;
            }
            let Some(offset) = child.cache().held_offset() else {
                record.clear_in_parent();
                continue;
            };
            let child_id = record.child_id();
            let placement = placement_for_child(placements, placement_indices, index, child_id);
            if let Some(placement) = placement {
                let position = Point {
                    x: placement.x + offset.x,
                    y: placement.y + offset.y,
                };
                child.place_at(parent, child_id, position, placement.z_index, context);
                record.mark_in_parent_placed();
            } else {
                record.mark_in_parent_origin();
            }
        }
    }
}

// What a node keeps for measuring its children, in their order, alongside
// the frame those children borrow during a pass — combined into one `Rc`
// allocation per parent. Up to two children fit inline in the 24-byte
// `SmallVec` header with no separate backing allocation.
pub(super) struct LayoutChildren {
    pub(super) frame: LayoutChildFrame,
    list: RefCell<SmallVec<[LayoutChildMeasurable; 2]>>,
}

const _: () = assert!(
    size_of::<LayoutChildren>() <= 40,
    "LayoutChildren stays at most 40 B"
);

impl LayoutChildren {
    #[cfg(test)]
    pub(super) fn empty() -> Self {
        Self {
            frame: LayoutChildFrame::new(),
            list: RefCell::new(SmallVec::new()),
        }
    }

    fn with_capacity(count: usize) -> Self {
        Self {
            frame: LayoutChildFrame::new(),
            list: RefCell::new(SmallVec::with_capacity(count)),
        }
    }

    // Binds again the child at `position`, when it is `child_id` and its
    // record holds: see `LayoutParts::rebind_unchanged`.
    #[inline]
    fn rebind_unchanged(
        this: &Rc<Self>,
        list: &[LayoutChildMeasurable],
        position: usize,
        child_id: NodeId,
        pass: &LayoutBuilderState,
    ) -> bool {
        list.get(position).is_some_and(|child| {
            child.record().node_id.get() == Some(child_id) && child.rebind_unchanged(this, pass)
        })
    }

    // Binds the child `child_id`, as `binding` reads it, at `position`,
    // for a pass `bind_children` bound.
    fn bind(
        (this, parent_parts): (&Rc<Self>, &Rc<LayoutParts>),
        list: &mut SmallVec<[LayoutChildMeasurable; 2]>,
        (position, child_id): (usize, NodeId),
        binding: LayoutChildBinding<'_>,
        pass: &LayoutBuilderState,
    ) {
        if position == list.len() {
            list.push(LayoutChildMeasurable::new(Rc::clone(binding.parts)));
        } else if !Rc::ptr_eq(&list[position], binding.parts) {
            Self::bind_at(list, position, binding.parts);
        }
        binding
            .parts
            .bind_child(child_id, &binding, (this, Some(parent_parts)), pass);
    }

    // Lets go of the children from `len` on. Inlined: a bind nearly always
    // keeps every child.
    #[inline]
    fn truncate_list(this: &Rc<Self>, list: &mut SmallVec<[LayoutChildMeasurable; 2]>, len: usize) {
        if len < list.len() {
            Self::release_from(this, list, len);
        }
    }

    // Lets go of the children from `len` on: each record this node still
    // holds starts over.
    #[inline(never)]
    fn release_from(this: &Rc<Self>, list: &mut SmallVec<[LayoutChildMeasurable; 2]>, len: usize) {
        for child in &list[len..] {
            if child.record().is_of(this) {
                child.record().release();
            }
        }
        list.truncate(len);
    }

    // Puts `parts`, a child's, at `position`: from further on, where the
    // child was, or as a new entry.
    #[inline(never)]
    fn bind_at(
        list: &mut SmallVec<[LayoutChildMeasurable; 2]>,
        position: usize,
        parts: &Rc<LayoutParts>,
    ) {
        let from = match list[position..]
            .iter()
            .position(|child| Rc::ptr_eq(child, parts))
        {
            Some(offset) => position + offset,
            None => {
                list.push(LayoutChildMeasurable::new(Rc::clone(parts)));
                list.len() - 1
            }
        };
        list.swap(position, from);
    }
}

// A node that goes lets its children go.
impl Drop for LayoutChildren {
    fn drop(&mut self) {
        let this: *const Self = self;
        for child in self.list.get_mut().drain(..) {
            if child.record().is_of_ptr(this) {
                child.record().release();
            }
        }
    }
}
