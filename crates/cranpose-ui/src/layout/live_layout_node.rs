//! A node of the layout tree, a layout node or a subcompose node, read
//! through one type.

use cranpose_core::{Applier, MemoryApplier, Node, NodeError, NodeId};
use cranpose_foundation::SemanticsConfiguration;

use crate::{
    modifier::Point,
    render_state::AppContext,
    subcompose_layout::{SubcomposeLayoutNode, SubcomposeSlot},
    widgets::nodes::{ChildPlacement, LayoutNode, LayoutParts, LayoutState, NodeCache},
};

pub(super) enum LiveLayoutNode<'a> {
    Layout(&'a LayoutNode),
    Subcompose(&'a SubcomposeLayoutNode),
}

impl LiveLayoutNode<'_> {
    pub(super) fn state(&self) -> LayoutState {
        match self {
            Self::Layout(node) => node.layout_state(),
            Self::Subcompose(node) => node.layout_state(),
        }
    }

    fn id(&self) -> Option<NodeId> {
        match self {
            Self::Layout(node) => node.node_id(),
            Self::Subcompose(node) => node.id(),
        }
    }

    pub(super) fn parent(&self) -> Option<NodeId> {
        match self {
            Self::Layout(node) => node.parent(),
            Self::Subcompose(node) => node.parent(),
        }
    }

    pub(super) fn is_window_root(&self) -> bool {
        matches!(self, Self::Layout(node) if node.is_window_root())
    }

    pub(super) fn extend_children(&self, out: &mut Vec<NodeId>) {
        match self {
            Self::Layout(node) => node.children.extend_into(out),
            Self::Subcompose(node) => node.with_active_children(|ids| out.extend_from_slice(ids)),
        }
    }

    pub(super) fn for_each_child(&self, mut visit: impl FnMut(NodeId)) {
        match self {
            Self::Layout(node) => node.children.iter().for_each(visit),
            Self::Subcompose(node) => {
                node.with_active_children(|ids| ids.iter().copied().for_each(&mut visit));
            }
        }
    }

    pub(super) fn contains_child(&self, child: NodeId) -> bool {
        match self {
            Self::Layout(node) => node.children.contains(child),
            Self::Subcompose(node) => node.with_active_children(|ids| ids.contains(&child)),
        }
    }

    pub(super) fn semantics(&self) -> Option<SemanticsConfiguration> {
        match self {
            Self::Layout(node) => node.semantics_configuration(),
            Self::Subcompose(node) => node.semantics_configuration(),
        }
    }

    // A slot host of a subcompose node, which lays out nothing itself: its
    // subcompose node measures and places the slot's content.
    pub(super) fn is_virtual(&self) -> bool {
        matches!(self, Self::Layout(node) if Node::is_virtual(*node))
    }

    pub(super) fn parts(&self) -> &LayoutParts {
        match self {
            Self::Layout(node) => node.layout_parts(),
            Self::Subcompose(node) => node.layout_parts(),
        }
    }

    // The node's measurement cache, which holds its layout flags.
    pub(super) fn cache(&self) -> &NodeCache {
        self.parts().cache()
    }

    pub(super) fn is_placed(&self) -> bool {
        self.parts().layout_state().is_placed()
    }

    // Whether the parent's last measure placed the node.
    pub(super) fn has_in_parent(&self) -> bool {
        self.parts().record().has_in_parent()
    }

    // Where the parent's last measure placed the node, given the parent's
    // content offset.
    pub(super) fn in_parent(&self, parent_content_offset: Point) -> Option<Point> {
        let parts = self.parts();
        parts
            .record()
            .in_parent_offset_from(parent_content_offset, parts)
    }

    // Notes that the parent's measure placed the node at its retained position.
    pub(super) fn keep_in_parent(&self) {
        self.parts().record().mark_in_parent_placed();
    }

    pub(super) fn subcompose_slot(&self) -> Option<SubcomposeSlot> {
        self.parts().record().subcompose_slot()
    }

    pub(super) fn parent_data(&self) -> crate::modifier::SharedParentData {
        match self {
            Self::Layout(node) => node.parent_data(),
            Self::Subcompose(node) => node.parent_data(),
        }
    }

    // Places the node where `placer` placed it with `at`.
    pub(super) fn place(&self, at: ChildPlacement, placer: NodeId, context: &AppContext) {
        self.parts()
            .layout_state()
            .place_child(self.id(), at, Some(placer), context);
    }

    // Places the node again where `placer` last placed it.
    pub(super) fn stay_placed(&self, placer: NodeId, context: &AppContext) {
        let state = self.parts().layout_state();
        let position = state.position();
        state.place(self.id(), position, Some(placer), context);
    }
}

pub(super) fn read_live_layout_node<R>(
    applier: &mut MemoryApplier,
    node_id: NodeId,
    read: impl FnOnce(LiveLayoutNode<'_>) -> R,
) -> Result<Option<R>, NodeError> {
    let node = match applier.get_mut(node_id) {
        Ok(node) => node.as_any_mut(),
        Err(NodeError::Missing { .. }) => return Ok(None),
        Err(err) => return Err(err),
    };
    let live = if let Some(node) = node.downcast_ref::<LayoutNode>() {
        LiveLayoutNode::Layout(node)
    } else if let Some(node) = node.downcast_ref::<SubcomposeLayoutNode>() {
        LiveLayoutNode::Subcompose(node)
    } else {
        return Ok(None);
    };
    Ok(Some(read(live)))
}

pub(super) fn read_live_layout_node_with_generation<R>(
    applier: &MemoryApplier,
    node_id: NodeId,
    read: impl FnOnce(LiveLayoutNode<'_>, u32) -> R,
) -> Result<Option<R>, NodeError> {
    let (node, generation) = match applier.node_ref_with_generation(node_id) {
        Ok(found) => found,
        Err(NodeError::Missing { .. }) => return Ok(None),
        Err(err) => return Err(err),
    };
    let node: &dyn std::any::Any = node;
    let live = if let Some(node) = node.downcast_ref::<LayoutNode>() {
        LiveLayoutNode::Layout(node)
    } else if let Some(node) = node.downcast_ref::<SubcomposeLayoutNode>() {
        LiveLayoutNode::Subcompose(node)
    } else {
        return Ok(None);
    };
    Ok(Some(read(live, generation)))
}
