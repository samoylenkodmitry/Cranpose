// The nodes that wait for a layout pass: those that measure again and those
// that place their content elsewhere.

use std::cell::RefCell;

use cranpose_core::NodeId;

use super::{
    AppContext, dirty_node_set::LayoutRepass, request_render_invalidation, with_render_state,
};
use crate::layout::{LayoutBuilderState, PlaceContent};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the nodes that wait for a layout pass"
)]
impl AppContext {
    /// Appends the nodes that wait for a layout repass and measure in it,
    /// sorted, to `nodes`. A node whose content alone moves, as a scrolled
    /// one, is not named: the pass notes its geometry if it moved.
    pub fn pending_layout_repass_nodes_into(&self, nodes: &mut Vec<NodeId>) {
        self.state
            .layout_repasses
            .borrow()
            .append_measured_sorted(nodes);
    }

    pub(crate) fn take_layout_repass_nodes(&self) -> Vec<NodeId> {
        self.state.layout_repasses.borrow_mut().take_dirty_nodes()
    }

    // The nodes whose content moves in the pass that runs, in ascending order.
    #[inline]
    pub(crate) fn moved_nodes(&self) -> &RefCell<Vec<NodeId>> {
        &self.state.moved_nodes
    }

    // What runs the modifiers of those nodes, once a node has asked for it.
    #[inline]
    pub(crate) fn place_content(&self) -> Option<PlaceContent> {
        self.state.place_content.get()
    }

    // Takes the nodes that place their content elsewhere into `placed`, and
    // gives those that measure again.
    pub(crate) fn take_layout_repasses(&self, placed: &mut Vec<NodeId>) -> Vec<NodeId> {
        self.state.layout_repasses.borrow_mut().take_split(placed)
    }
}

// Schedules a layout pass for the node `node_id`, whose modifiers place its
// content elsewhere, as a scroll does. The content keeps its measurement. A
// node that measures differently asks with `schedule_layout_repass`.
pub(crate) fn schedule_content_placement(node_id: NodeId) {
    with_render_state(|state| {
        state
            .place_content
            .set(Some(LayoutBuilderState::place_content_again));
        state
            .layout_repasses
            .borrow_mut()
            .schedule_layout(node_id, LayoutRepass::Place);
    });
    request_render_invalidation();
}
