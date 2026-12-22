//! What a node's layout shares: its layout state, measurement cache and
//! runtime state, stored inline in a thread-local `PartsSlab` slot.

use std::cell::RefCell;

use cranpose_core::NodeId;
use cranpose_ui_graphics::{Rect, Size};
use cranpose_ui_layout::{Constraints, ConstraintsHold, Placement};

use super::{ChildPlacement, LayoutCells, NodeCache, PartsIndex};
use crate::{
    layout::{LayoutChildMeasureState, LayoutRuntimeState, MeasuredNode},
    render_state::AppContext,
};

// What layout reaches of a node without the applier, and what its parent's
// record of it, its kept measurement and its draws' coordinator rects reach
// through `PartsHandle`: one contiguous 128 B record inside `PartsSlot`.
#[repr(C)]
pub(crate) struct LayoutParts {
    cache: NodeCache,
    layout_state: LayoutCells,
    runtime_state: RefCell<LayoutRuntimeState>,
    // The record the node's parent keeps of it.
    record: LayoutChildMeasureState,
}

const _: () = assert!(
    size_of::<LayoutParts>() <= 128,
    "LayoutParts stays at most 128 B"
);

impl LayoutParts {
    pub(crate) fn new(runtime_state: LayoutRuntimeState) -> Self {
        Self {
            cache: NodeCache::default(),
            layout_state: LayoutCells::default(),
            runtime_state: RefCell::new(runtime_state),
            record: LayoutChildMeasureState::default(),
        }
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

    #[inline]
    pub(crate) fn cached_measurement(&self, constraints: Constraints) -> Option<MeasuredNode> {
        self.cache
            .get_measurement(constraints, self.layout_state.size())
    }

    #[inline]
    pub(crate) fn reuse_measurement(&self, constraints: Constraints) -> Option<MeasuredNode> {
        self.cache
            .reuse_measurement(constraints, self.layout_state.size())
    }

    #[inline]
    pub(crate) fn held_size_and_hold(&self) -> Option<(Size, ConstraintsHold)> {
        self.cache.held_size_and_hold(self.layout_state.size())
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

    // Places node `node_id`, whose parts these are, where `placer` placed it
    // with `at`.
    pub(crate) fn place(
        &self,
        key: PartsIndex,
        node_id: Option<NodeId>,
        at: ChildPlacement,
        placer: Option<NodeId>,
        context: &AppContext,
    ) {
        self.layout_state
            .place_child(key, node_id, at, placer, context);
    }

    pub(crate) fn set_size(&self, node_id: Option<NodeId>, size: Size, context: &AppContext) {
        self.layout_state.set_size(node_id, size, context);
    }

    // Clears the placed flag of node `node_id`, whose parts these are, at the
    // start of a layout pass.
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
    pub(crate) fn placed_coordinator_rect(
        &self,
        key: PartsIndex,
        ordinal: usize,
        node_size: Size,
    ) -> Option<Rect> {
        self.runtime_state.borrow().placed_coordinator_rect(
            key,
            ordinal,
            node_size,
            self.layout_state.content_offset(key),
        )
    }
}
