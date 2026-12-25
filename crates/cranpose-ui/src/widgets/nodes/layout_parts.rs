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
    widgets::held_policy::{StoredMeasurePolicy, StoredPolicyCell},
};

// What layout reaches of a node without the applier, and what its parent's
// record of it, its kept measurement and its draws' coordinator rects share:
// one allocation, so the measure path that reads them fetches them together.
// Field order keeps `cache` (32 B, align 8) at offset 0 followed by
// `layout_state` (24 B), `runtime_state` (48 B, align 8), `record` (12 B)
// and `measure_policy` (4 B) for 120 B with zero padding.
#[repr(C)]
pub(crate) struct LayoutParts {
    cache: NodeCache,
    layout_state: LayoutCells,
    runtime_state: RefCell<LayoutRuntimeState>,
    // The record the node's parent keeps of it.
    record: LayoutChildMeasureState,
    measure_policy: StoredPolicyCell,
}

// Past 120 B, `Rc<LayoutParts>` moves from glibc's 144 B slab to 160 B
// (+16 B/node across every node on the Wall).
const _: () = assert!(
    size_of::<LayoutParts>() <= 120,
    "LayoutParts stays at most 120 B"
);

impl LayoutParts {
    pub(crate) fn new(measure_policy: StoredMeasurePolicy) -> Self {
        Self {
            cache: NodeCache::default(),
            layout_state: LayoutCells::default(),
            runtime_state: RefCell::new(LayoutRuntimeState::default()),
            record: LayoutChildMeasureState::default(),
            measure_policy: StoredPolicyCell::new(measure_policy),
        }
    }

    // Parts with the empty measure policy, whose runtime state stays empty:
    // a subcompose node measures its children through a policy of its own.
    pub(crate) fn empty() -> Self {
        Self::new(StoredMeasurePolicy::empty())
    }

    // Lets go of what the node held, as it leaves the tree for the recycle
    // pool: its parent's record of it, its children and its measure policy.
    // A record that matched the node's revision matches it no more. The
    // block keeps its room for the node that takes it.
    pub(crate) fn release_for_recycle(&self, parent_id: Option<NodeId>) {
        self.cache.advance_revision();
        self.record.start_over();
        self.measure_policy.clear();
        self.runtime_state
            .borrow_mut()
            .release_for_recycle(parent_id);
    }

    // Releases any bound children naming `parent_id` before the node's ID
    // leaves the tree or changes.
    #[inline]
    pub(crate) fn release_children(&self, parent_id: NodeId) {
        if let Ok(mut runtime) = self.runtime_state.try_borrow_mut() {
            runtime.release_children(Some(parent_id));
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
        parts.measure_policy.refill(policy);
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

    #[inline]
    pub(crate) fn measure_policy(&self) -> &StoredPolicyCell {
        &self.measure_policy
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

    // Where the last measure placed the coordinator `ordinal` of a node of
    // `node_size`, as `CoordinatorRect` names it; `None` before layout placed
    // it.
    pub(crate) fn placed_coordinator_rect(&self, ordinal: usize, node_size: Size) -> Option<Rect> {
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
