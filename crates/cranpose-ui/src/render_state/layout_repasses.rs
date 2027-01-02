// The nodes that wait for a layout pass: those that measure again and those
// whose content alone moves.

use cranpose_core::NodeId;

use super::{AppContext, ContentMoves, require_current_app_context};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the nodes that wait for a layout pass"
)]
impl AppContext {
    /// Whether a layout repass waits, as [`has_pending_layout_repasses`]
    /// says in the current context.
    pub fn has_pending_layout_repasses(&self) -> bool {
        self.state.layout_repasses.borrow().has_pending_repass()
            || self.state.content_moves.has_asked()
    }

    /// Appends the nodes waiting for a layout repass, sorted, to `nodes`. A
    /// node whose content alone moves, as a scrolled one, is not named: the
    /// pass notes its geometry if it moved.
    pub fn pending_layout_repass_nodes_into(&self, nodes: &mut Vec<NodeId>) {
        self.state.layout_repasses.borrow().append_sorted(nodes);
    }

    // Takes the nodes that measure again.
    pub(crate) fn take_measured_layout_repasses(&self) -> Vec<NodeId> {
        self.state.layout_repasses.borrow_mut().take_dirty_nodes()
    }

    // The nodes whose content alone moves.
    #[inline]
    pub(crate) fn content_moves(&self) -> &ContentMoves {
        &self.state.content_moves
    }
}

/// Returns true if any layout repasses are pending.
pub fn has_pending_layout_repasses() -> bool {
    require_current_app_context("render state access").has_pending_layout_repasses()
}

/// Returns a stable snapshot of pending layout repass node IDs without consuming them.
pub fn pending_layout_repass_nodes_snapshot() -> Vec<NodeId> {
    let context = require_current_app_context("render state access");
    let mut nodes = Vec::new();
    context.pending_layout_repass_nodes_into(&mut nodes);
    context
        .content_moves()
        .asked
        .borrow()
        .append_sorted(&mut nodes);
    nodes.sort_unstable();
    nodes.dedup();
    nodes
}

/// Takes all pending layout repass node IDs.
///
/// The caller should iterate over these and call `bubble_layout_dirty` for each.
pub fn take_layout_repass_nodes() -> Vec<NodeId> {
    let context = require_current_app_context("render state access");
    let mut nodes = context.take_measured_layout_repasses();
    context.content_moves().append_asked(&mut nodes);
    nodes.sort_unstable();
    nodes.dedup();
    nodes
}
