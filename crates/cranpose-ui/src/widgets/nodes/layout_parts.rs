//! What a node's layout shares: its layout state, measurement cache and
//! runtime state, in one allocation.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::NodeId;
use cranpose_ui_graphics::{Rect, Size};
use cranpose_ui_layout::{AlignmentLines, Constraints, ConstraintsHold, Placement};

use super::{LayoutCells, NodeCache};
use crate::{
    layout::{LayoutChildMeasureState, LayoutRuntimeState, MeasuredNode},
    render_state::AppContext,
    widgets::held_policy::StoredMeasurePolicy,
};

// What layout reaches of a node without the applier, and what its parent's
// record of it, its kept measurement and its draws' coordinator rects share:
// one allocation, so the measure path that reads them fetches them together.
// The fields keep their order: the runtime state, built from the node's
// policy, goes into the block whole, and a first field of more than 128 B
// that is built off the block goes in by a memcpy call.
#[repr(C)]
pub(crate) struct LayoutParts {
    cache: NodeCache,
    layout_state: LayoutCells,
    // The record the node's parent keeps of it.
    record: LayoutChildMeasureState,
    runtime_state: RefCell<LayoutRuntimeState>,
}

// Past 136 B, the block an `Rc` of the parts takes moves to the C library
// allocator's next size, which a scroll that makes nodes pays for.
const _: () = assert!(
    size_of::<LayoutParts>() <= 136,
    "LayoutParts stays at most 136 B"
);

impl LayoutParts {
    pub(crate) fn new(runtime_state: LayoutRuntimeState) -> Self {
        Self {
            cache: NodeCache::default(),
            layout_state: LayoutCells::default(),
            record: LayoutChildMeasureState::default(),
            runtime_state: RefCell::new(runtime_state),
        }
    }

    // Parts with the empty measure policy, whose runtime state stays empty:
    // a subcompose node measures its children through a policy of its own.
    pub(crate) fn empty() -> Self {
        Self::new(LayoutRuntimeState::new(StoredMeasurePolicy::empty()))
    }

    // Lets go of what the node held, as it leaves the tree for the recycle
    // pool: its parent's record of it, its children and its measure policy.
    // A record that matched the node's revision matches it no more. The
    // block keeps its room for the node that takes it.
    pub(crate) fn release_for_recycle(&self, parent_id: Option<NodeId>) {
        self.cache.advance_revision();
        self.cache.mark_all_sync_dirty();
        self.cache.clear_cold();
        self.record.start_over();
        self.runtime_state
            .borrow_mut()
            .release_for_recycle(parent_id);
    }

    // Releases bound child records when the owning `LayoutNode` drops without
    // going through `release_for_recycle`.
    pub(crate) fn release_children_for(&self, parent_id: NodeId) {
        if let Ok(mut runtime_state) = self.runtime_state.try_borrow_mut() {
            runtime_state.release_children(Some(parent_id));
        }
    }

    // Makes `parts`, which `release_for_recycle` let go of, the parts of a
    // new node that `policy` measures, in place. Only parts that no one else
    // reaches refill: no parent's list, no draw's coordinator rect and no
    // child's record holds them. Gives `policy` back otherwise. Inlined: a
    // shell made fresh shares its parts, and its fill reads the count alone.
    #[inline]
    pub(crate) fn refill(
        parts: &Rc<Self>,
        policy: StoredMeasurePolicy,
    ) -> Result<(), StoredMeasurePolicy> {
        // Another holder of the parts may be in a borrow of them: the count
        // of holders comes before the borrow.
        if Rc::strong_count(parts) != 1 {
            return Err(policy);
        }
        Self::refill_held(parts, policy)
    }

    #[inline(never)]
    fn refill_held(
        parts: &Rc<Self>,
        policy: StoredMeasurePolicy,
    ) -> Result<(), StoredMeasurePolicy> {
        if Rc::weak_count(parts) != 0 {
            return Err(policy);
        }
        parts.runtime_state.borrow_mut().refill(policy);
        parts.cache.start_over();
        parts.layout_state.start_over();
        Ok(())
    }

    pub(crate) fn cache(&self) -> &NodeCache {
        &self.cache
    }

    #[inline]
    pub(crate) fn clear_cache(&self) {
        self.cache.clear();
    }

    #[inline]
    pub(crate) fn mark_modifier_and_parent_data_dirty(&self) {
        self.cache.mark_modifier_dirty();
        self.record.mark_parent_data_dirty();
        self.layout_state.clear_ordinal_one_fills_node();
    }

    #[inline]
    pub(crate) fn mark_all_sync_dirty(&self) {
        self.cache.mark_all_sync_dirty();
        self.record.mark_parent_data_dirty();
        self.layout_state.clear_ordinal_one_fills_node();
    }

    #[inline]
    pub(crate) fn activate_cache(&self, epoch: u32) {
        self.cache.activate(epoch);
    }

    #[inline]
    pub(crate) fn held_measurement(&self) -> Option<MeasuredNode> {
        self.cache.held_measurement(self.layout_state.size())
    }

    pub(crate) fn hold_all_lines(&self, lines: AlignmentLines) {
        self.cache.hold_all_lines(lines, self.layout_state.size());
    }

    #[inline]
    pub(crate) fn cached_measurement(&self, constraints: Constraints) -> Option<MeasuredNode> {
        self.cache
            .measurement_for(constraints, self.layout_state.size())
    }

    #[inline]
    pub(crate) fn lookup_keep_or_leaf(
        &self,
        constraints: Constraints,
    ) -> Option<super::KeptOrLeaf> {
        self.cache
            .lookup_keep_or_leaf(constraints, self.layout_state.size())
    }

    // Whether the cache holds a measurement for `constraints`, which it is
    // for from here on.
    #[inline]
    pub(crate) fn reuse_measurement(&self, constraints: Constraints) -> bool {
        self.cache.reuse_for(constraints, self.layout_state.size())
    }

    // The size of the last measurement as the parent sees it.
    #[inline]
    pub(crate) fn seen_size(&self) -> Size {
        self.cache.seen_size(self.layout_state.size())
    }

    #[inline]
    pub(crate) fn held_size_and_hold(&self) -> Option<(Size, ConstraintsHold)> {
        self.cache.held_size_and_hold(self.layout_state.size())
    }

    #[inline]
    pub(crate) fn held_max_ranges(
        &self,
    ) -> Option<(
        cranpose_ui_layout::BoundRange,
        cranpose_ui_layout::BoundRange,
    )> {
        self.cache.held_max_ranges(self.layout_state.size())
    }

    pub(crate) fn forget_held_constraints(&self) -> bool {
        self.cache.forget_held_constraints()
    }

    #[inline]
    pub(crate) fn store_kept_measurement(&self, constraints: Constraints) {
        self.cache
            .store_kept_measurement(constraints, self.layout_state.size());
    }

    pub(crate) fn layout_state(&self) -> &LayoutCells {
        &self.layout_state
    }

    pub(crate) fn record(&self) -> &LayoutChildMeasureState {
        &self.record
    }

    pub(crate) fn set_size(&self, node_id: Option<NodeId>, size: Size, context: &AppContext) {
        self.layout_state.set_size(node_id, size, context);
    }

    // Clears the placed flag of node `node_id`, whose parts these are: it
    // leaves the scene unless this pass places it again.
    #[cfg_attr(not(target_os = "espidf"), inline)]
    pub(crate) fn clear_placed(&self, node_id: Option<NodeId>, context: &AppContext) {
        self.layout_state.clear_placed(node_id, context);
    }

    // Notes whether `placements`, the node's latest, give a child a z index
    // other than 0.
    pub(crate) fn note_child_placements(&self, placements: &[Placement]) {
        let with_z = placements.iter().any(|placement| placement.z_index != 0.0);
        self.layout_state.set_places_children_with_z_index(with_z);
    }

    pub(crate) fn runtime_state(&self) -> &RefCell<LayoutRuntimeState> {
        &self.runtime_state
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) fn runtime_state_mut(&mut self) -> &mut LayoutRuntimeState {
        self.runtime_state.get_mut()
    }

    // Where the last measure placed the coordinator `ordinal` of a node of
    // `node_size`, as `CoordinatorRect` names it; `None` before layout placed
    // it.
    #[inline]
    pub(crate) fn placed_coordinator_rect(&self, ordinal: usize, node_size: Size) -> Option<Rect> {
        if ordinal == 1 && self.layout_state.ordinal_one_fills_size(node_size) {
            return Some(Rect::from_size(node_size));
        }
        self.placed_coordinator_rect_slow(ordinal, node_size)
    }

    #[inline(never)]
    fn placed_coordinator_rect_slow(&self, ordinal: usize, node_size: Size) -> Option<Rect> {
        self.runtime_state
            .borrow()
            .placed_coordinator_rect(ordinal, node_size, || self.layout_state.content_offset())
    }
}

// A node whose last placement gave a child a z index counts among the
// scene's reasons to order siblings until its parts end.
impl Drop for LayoutParts {
    fn drop(&mut self) {
        if self.layout_state.places_children_with_z_index() {
            super::layout_state::count_z_index_placer(false);
        }
    }
}
