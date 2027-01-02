// The nodes that place their content elsewhere in a layout pass, as a scrolled
// one does, while everything measures as before.

use std::cell::{Cell, RefCell};

use cranpose_core::NodeId;

use super::{request_render_invalidation, with_render_state};
use crate::layout::{CONTENT_MOVER, ContentMover};

#[derive(Default)]
pub(crate) struct ContentMoves {
    // Those that asked since the last pass, each as often as it did.
    pub(crate) asked: RefCell<Vec<NodeId>>,
    // Those of the pass that runs, each once and in ascending order.
    pub(crate) moving: RefCell<Vec<NodeId>>,
    // The first request names it, so an application that scrolls nothing does
    // not link it.
    pub(crate) mover: Cell<Option<&'static ContentMover>>,
}

// Schedules a layout pass for the node `node_id`, whose modifiers place its
// content elsewhere, as a scroll does. The content keeps its measurement. A
// node that measures differently asks with `schedule_layout_repass`.
pub(crate) fn schedule_content_placement(node_id: NodeId) {
    with_render_state(|state| {
        let moves = &state.content_moves;
        moves.mover.set(Some(&CONTENT_MOVER));
        moves.asked.borrow_mut().push(node_id);
    });
    request_render_invalidation();
}
