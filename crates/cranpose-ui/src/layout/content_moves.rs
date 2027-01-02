//! Nodes whose modifiers place their content elsewhere while everything
//! measures as before, as a scroll does. Their modifiers alone run again: the
//! measure policy keeps its last answer, and the children keep their places in
//! the content.

use std::rc::Rc;

use cranpose_core::{MemoryApplier, NodeError, NodeId};

use super::{LayoutBuilderState, MeasuredNode, live_layout_node::live_layout_node};
use crate::{
    render_state::ContentMoves,
    widgets::nodes::{LayoutNode, LayoutParts, NodeCache, PolicyAnswer},
};

// What moves the content of nodes in a pass.
pub(crate) struct ContentMover {
    // Marks the nodes that asked for it, before the pass.
    pub(super) mark: fn(&mut MemoryApplier, &ContentMoves),
    // Runs the modifiers of a node whose content moves, at the constraints that
    // it measured with. `None` when it has to measure.
    pub(super) place: fn(
        &Rc<LayoutBuilderState>,
        NodeId,
        &Rc<LayoutParts>,
    ) -> Result<Option<MeasuredNode>, NodeError>,
    // Ends the moves of the pass.
    pub(super) end: fn(&LayoutBuilderState),
}

pub(crate) static CONTENT_MOVER: ContentMover = ContentMover {
    mark: mark_moves,
    place: LayoutBuilderState::place_content_again,
    end: LayoutBuilderState::end_moves,
};

// The nodes that have to measure are marked already.
fn mark_moves(applier: &mut MemoryApplier, moves: &ContentMoves) {
    let mut moving = moves.moving.take();
    // Those of a pass that did not come to its end.
    forget_moves(applier, &mut moving);
    moving.append(&mut moves.asked.borrow_mut());
    moving.sort_unstable();
    moving.dedup();
    moving.retain(|&node_id| mark_moved(applier, node_id));
    moves.moving.replace(moving);
}

// Forgets the nodes whose content moved in a pass. One that the pass did not
// reach measures when a later one does.
fn forget_moves(applier: &MemoryApplier, moving: &mut Vec<NodeId>) {
    for node_id in moving.drain(..) {
        if let Some(node) = live_layout_node(applier, node_id)
            && node.cache().dirt().any()
        {
            node.cache().mark_needs_layout();
        }
    }
}

// Marks `node_id` for the next pass. Whether its content alone moves: a node
// that needs a measure anyway gets one. One whose content moves is marked as a
// node with a changed child, so that a pass keeps its measurement.
fn mark_moved(applier: &mut MemoryApplier, node_id: NodeId) -> bool {
    let moves = applier
        .typed_ref::<LayoutNode>(node_id)
        .is_some_and(|node| {
            let cache = node.cache();
            cache.has_measurement()
                && cache.has_children()
                && cache.is_direct_ready()
                && !cache.has_self_dirt()
                && !node.is_window_root()
        });
    cranpose_core::bubble_layout_dirty(applier, node_id);
    if moves && let Some(node) = applier.typed_ref::<LayoutNode>(node_id) {
        let mut dirt = node.cache().dirt();
        dirt.layout = false;
        dirt.descendant.layout = true;
        node.cache().restore_dirt(dirt);
    }
    moves
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the nodes whose content moves in their file"
)]
impl LayoutBuilderState {
    // Whether the content of any node moves in this pass.
    #[inline]
    pub(super) fn content_moves(&self) -> bool {
        !self.context.content_moves().moving.borrow().is_empty()
    }

    // Whether the content of `node_id` moves in this pass.
    #[inline]
    pub(super) fn places_content_again(&self, node_id: NodeId) -> bool {
        let moving = self.context.content_moves().moving.borrow();
        moving.binary_search(&node_id).is_ok()
    }

    fn place_content_again(
        self: &Rc<Self>,
        node_id: NodeId,
        parts: &Rc<LayoutParts>,
    ) -> Result<Option<MeasuredNode>, NodeError> {
        let cache = parts.cache();
        let (Some(constraints), Some(answer)) =
            (cache.measured_constraints(), cache.policy_answer())
        else {
            return Ok(None);
        };
        let size = self
            .run_modifiers_alone(
                (node_id, parts),
                parts.runtime_state().borrow(),
                constraints,
                &answer,
            )
            .map_err(|err| *err)?;
        Ok(size.and_then(|_| parts.held_measurement()))
    }

    // Keeps what the measure policy of a node with children answered, once the
    // content of the node has moved.
    #[inline]
    pub(super) fn note_policy_answer(
        &self,
        node_id: NodeId,
        cache: &NodeCache,
        answer: PolicyAnswer,
    ) {
        if self.places_content_again(node_id) {
            cache.keep_policy_answer(answer);
        } else {
            cache.renew_policy_answer(answer);
        }
    }

    // Ends the moves of the pass, if it had any.
    #[inline]
    pub(super) fn leave_moves(&self) {
        if self.content_moves()
            && let Some(mover) = self.context.content_moves().mover.get()
        {
            (mover.end)(self);
        }
    }

    fn end_moves(&self) {
        if let Ok(applier) = self.applier.try_borrow() {
            let moves = self.context.content_moves();
            forget_moves(&applier, &mut moves.moving.borrow_mut());
        }
    }
}
