//! The children that a node's last measure placed, in its order, each with
//! what the measure kept of it in the child's record.

use std::rc::Rc;

use cranpose_core::{Applier, MemoryApplier, NodeError, NodeId};

use super::{MeasuredNode, live_layout_node::read_live_layout_node};
use crate::{
    modifier::Point,
    subcompose_layout::SubcomposeLayoutNode,
    widgets::nodes::{LayoutNode, LayoutParts},
};

// A layout node lists its children in its records, read with its content
// offset, which places each child in it; a subcompose node lists the
// children its last measure placed.
pub(super) enum PlacedChildren {
    Layout(Rc<LayoutParts>, Point, usize),
    Subcompose(NodeId),
    Leaf,
}

impl PlacedChildren {
    pub(super) fn of(applier: &mut MemoryApplier, node_id: NodeId) -> Self {
        let Ok(node) = applier.get_mut(node_id) else {
            return Self::Leaf;
        };
        let any = node.as_any_mut();
        if let Some(layout) = any.downcast_ref::<LayoutNode>() {
            return Self::layout(Rc::clone(layout.layout_parts()));
        }
        if any.downcast_ref::<SubcomposeLayoutNode>().is_some() {
            return Self::Subcompose(node_id);
        }
        Self::Leaf
    }

    // The children of the layout node whose parts are `parts`. Its content
    // offset is read once for all of them: an offset outside the cells'
    // inline encoding costs a table lookup each read.
    pub(super) fn layout(parts: Rc<LayoutParts>) -> Self {
        let children = parts.runtime_state().borrow().child_states().len();
        // A node with no children places nothing in its content offset.
        let content_offset = if children == 0 {
            Point::default()
        } else {
            parts.layout_state().content_offset()
        };
        Self::Layout(parts, content_offset, children)
    }

    // How many children the list holds, placed or not.
    pub(super) fn len(&self, applier: &mut MemoryApplier) -> usize {
        match self {
            Self::Layout(_, _, children) => *children,
            Self::Subcompose(node_id) => applier
                .with_node::<SubcomposeLayoutNode, _>(*node_id, |node| {
                    node.with_active_children(<[NodeId]>::len)
                })
                .unwrap_or_default(),
            Self::Leaf => 0,
        }
    }

    // The child at `index`, with where the last measure placed it: `None`
    // there for a child the measure did not place. A subcompose node placed
    // each of its children; one of another kind, which keeps no record,
    // reads as placed at the origin. `None` past the last child.
    pub(super) fn get(
        &self,
        applier: &mut MemoryApplier,
        index: usize,
    ) -> Result<Option<(NodeId, Option<Point>)>, NodeError> {
        match self {
            Self::Layout(parts, content_offset, _) => {
                Ok(Self::listed(parts, *content_offset, index))
            }
            Self::Subcompose(node_id) => {
                let found = applier
                    .with_node::<SubcomposeLayoutNode, _>(*node_id, |node| {
                        let child =
                            node.with_active_children(|children| children.get(index).copied())?;
                        Some((child, node.layout_parts().layout_state().content_offset()))
                    })
                    .ok()
                    .flatten();
                let Some((child, parent_content_offset)) = found else {
                    return Ok(None);
                };
                let kept = read_live_layout_node(applier, child, |node| {
                    node.in_parent(parent_content_offset)
                })?;
                Ok(Some((child, Some(kept.flatten().unwrap_or_default()))))
            }
            Self::Leaf => Ok(None),
        }
    }

    // The child at `index` as `get` reads it, for a layout node, which
    // lists its children itself, so a walk takes and flushes no applier
    // borrow for each child; `None` for a node of another kind, which `get`
    // reads through the applier.
    pub(super) fn listed_child(&self, index: usize) -> Option<Option<(NodeId, Option<Point>)>> {
        match self {
            Self::Layout(parts, content_offset, _) => {
                Some(Self::listed(parts, *content_offset, index))
            }
            Self::Subcompose(_) | Self::Leaf => None,
        }
    }

    fn listed(
        parts: &LayoutParts,
        parent_content_offset: Point,
        index: usize,
    ) -> Option<(NodeId, Option<Point>)> {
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
        applier: &mut MemoryApplier,
        mut visit: impl FnMut(&mut MemoryApplier, NodeId, Point, &MeasuredNode) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let mut index = 0;
        while let Some((child, offset)) = self.get(applier, index)? {
            index += 1;
            let Some(offset) = offset else {
                continue;
            };
            let held =
                read_live_layout_node(applier, child, |node| node.parts().held_measurement())
                    .ok()
                    .flatten()
                    .flatten();
            match held {
                Some(held) => visit(applier, child, offset, &held)?,
                None => visit(applier, child, offset, &MeasuredNode::default())?,
            }
        }
        Ok(())
    }
}
