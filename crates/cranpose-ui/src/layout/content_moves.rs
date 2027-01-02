//! Nodes whose modifiers place their content elsewhere while everything
//! measures as before, as a scroll does. Their modifiers alone run again: the
//! measure policy keeps its last answer, and the children keep their places in
//! the content.

use std::rc::Rc;

use cranpose_core::{MemoryApplier, NodeError, NodeId};

use super::{LayoutBuilderState, MeasuredNode, live_layout_node::live_layout_node};
use crate::widgets::nodes::{LayoutNode, LayoutParts, NodeCache, PolicyAnswer};

// Marks `node_id` for the next pass. Whether its content alone moves: a node
// that needs a measure anyway gets one. One whose content moves is marked as a
// node with a changed child, so that a pass keeps its measurement.
pub(super) fn mark_moved(applier: &mut MemoryApplier, node_id: NodeId) -> bool {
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
        !self.frame_arena.borrow().moved.is_empty()
    }

    // Whether the content of `node_id` moves in this pass.
    #[inline]
    pub(super) fn places_content_again(&self, node_id: NodeId) -> bool {
        self.frame_arena
            .borrow()
            .moved
            .binary_search(&node_id)
            .is_ok()
    }

    // Runs the modifiers of a node whose content moves, at the constraints that
    // it measured with. `None` when it has to measure.
    #[cold]
    #[inline(never)]
    pub(super) fn place_content_again(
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
        let chain = parts
            .runtime_state()
            .borrow()
            .coordinator_chain
            .cached_inputs();
        let layout_state = parts.layout_state();
        let size = self
            .run_layout_parts_measure(
                (node_id, parts),
                parts.runtime_state().borrow(),
                chain,
                (layout_state.size(), layout_state.content_offset()),
                constraints,
                Some(&answer),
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

    // Ends the moves of a pass. A node that the pass did not reach measures
    // when a later one does.
    pub(super) fn leave_moves(&self) {
        let mut arena = self.frame_arena.borrow_mut();
        if arena.moved.is_empty() {
            return;
        }
        if let Ok(applier) = self.applier.try_borrow() {
            for &node_id in &arena.moved {
                if let Some(node) = live_layout_node(&applier, node_id)
                    && node.cache().dirt().any()
                {
                    node.cache().mark_needs_layout();
                }
            }
        }
        arena.moved.clear();
    }
}
