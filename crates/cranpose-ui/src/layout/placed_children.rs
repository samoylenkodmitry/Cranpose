//! The children that a node's last measure placed, in its order, each with
//! what the measure kept of it in the child's record.

use std::rc::Rc;

use cranpose_core::{MemoryApplier, NodeError, NodeId};

use super::{
    MeasuredNode, OwnSize,
    borrowed_tree::BorrowedTree,
    live_layout_node::{LiveLayoutNode, live_layout_node_cold as live_layout_node},
};
use crate::{
    modifier::Point, subcompose_layout::SubcomposeLayoutNode, widgets::nodes::LayoutParts,
};

// A layout node lists its children in its records; a subcompose node lists
// the children its last measure placed.
pub(super) enum PlacedChildren {
    Layout(Rc<LayoutParts>),
    Subcompose(NodeId),
    Leaf,
}

impl PlacedChildren {
    pub(super) fn of(applier: &MemoryApplier, node_id: NodeId) -> Self {
        match live_layout_node(applier, node_id) {
            Some(LiveLayoutNode::Layout(layout)) => Self::Layout(Rc::clone(layout.layout_parts())),
            Some(LiveLayoutNode::Subcompose(_)) => Self::Subcompose(node_id),
            None => Self::Leaf,
        }
    }

    // How many children the list holds, placed or not.
    pub(super) fn len(&self, applier: &MemoryApplier) -> usize {
        match self {
            Self::Layout(parts) => parts.runtime_state().borrow().child_states().len(),
            Self::Subcompose(node_id) => applier
                .typed_ref::<SubcomposeLayoutNode>(*node_id)
                .map_or_default(|node| node.with_active_children(<[NodeId]>::len)),
            Self::Leaf => 0,
        }
    }

    // The child at `index`, with where the last measure placed it: `None`
    // there for a child the measure did not place. A subcompose node placed
    // each of its children; one of another kind, which keeps no record,
    // reads as placed at the origin. `None` past the last child.
    pub(super) fn get(
        &self,
        applier: &MemoryApplier,
        index: usize,
    ) -> Option<(NodeId, Option<Point>)> {
        match self {
            Self::Layout(parts) => Self::listed(parts, index),
            Self::Subcompose(node_id) => {
                let subcompose = applier.typed_ref::<SubcomposeLayoutNode>(*node_id)?;
                let child =
                    subcompose.with_active_children(|children| children.get(index).copied())?;
                let parent_content_offset =
                    subcompose.layout_parts().layout_state().content_offset();
                let kept = live_layout_node(applier, child)
                    .and_then(|node| node.in_parent(parent_content_offset));
                Some((child, Some(kept.unwrap_or_default())))
            }
            Self::Leaf => None,
        }
    }

    fn listed(parts: &LayoutParts, index: usize) -> Option<(NodeId, Option<Point>)> {
        let parent_content_offset = parts.layout_state().content_offset();
        parts
            .runtime_state()
            .borrow()
            .child_states()
            .get(index)
            .map(|child| {
                let child_parts: &LayoutParts = child;
                let record = child_parts.record();
                (
                    record.child_id(),
                    record.in_parent_offset_from(parent_content_offset, child_parts),
                )
            })
    }

    // Runs `visit` on each placed child in order, with where the measure
    // placed it and the measurement it holds in its cache: a leaf of no size
    // for a child that holds none, as a node of another kind measures.
    pub(super) fn visit(
        &self,
        tree: &mut BorrowedTree<'_>,
        mut visit: impl FnMut(
            &mut BorrowedTree<'_>,
            NodeId,
            Point,
            &MeasuredNode,
        ) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let mut index = 0;
        while let Some((child, offset)) = self.get(tree, index) {
            index += 1;
            let Some(offset) = offset else {
                continue;
            };
            let held =
                live_layout_node(tree, child).and_then(|node| node.parts().held_measurement());
            let held = held.map(|held| with_own_size(tree, child, held));
            visit(tree, child, offset, &held.unwrap_or_default())?;
        }
        Ok(())
    }
}

// The measurement of `node` with the size of the node itself, which its bounds
// show.
pub(super) fn with_own_size(
    applier: &MemoryApplier,
    node: NodeId,
    measured: MeasuredNode,
) -> MeasuredNode {
    match (measured.own_size, live_layout_node(applier, node)) {
        (OwnSize::InLayoutState, Some(live)) => MeasuredNode {
            size: live.parts().layout_state().size(),
            ..measured
        },
        _ => measured,
    }
}
