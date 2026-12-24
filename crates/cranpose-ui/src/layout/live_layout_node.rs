//! A node of the layout tree, a layout node or a subcompose node, read
//! through one type.

use cranpose_core::{MemoryApplier, Node, NodeId};
use cranpose_foundation::{SemanticsReach, SemanticsSources};

use crate::{
    modifier::{ModifierChainHandle, Point},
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

    pub(super) fn id(&self) -> Option<NodeId> {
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

    pub(super) fn draws_on_mesh(&self) -> bool {
        match self {
            Self::Layout(node) => node.modifier_chain().draws_on_mesh(),
            Self::Subcompose(node) => node.with_modifier_chain(ModifierChainHandle::draws_on_mesh),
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

    pub(super) fn semantics_sources(&self) -> SemanticsSources {
        match self {
            Self::Layout(node) => node.semantics_sources(),
            Self::Subcompose(node) => node.semantics_sources(),
        }
    }

    // What the node's semantics said of its subtree when they were last
    // asked. A subcompose node does not keep it.
    pub(super) fn known_reach(&self) -> Option<SemanticsReach> {
        match self {
            Self::Layout(node) => node.known_semantics_reach(),
            Self::Subcompose(_) => None,
        }
    }

    // Keeps what `semantics_sources` said, for a node that remembers it.
    pub(super) fn keep_reach(&self, reach: SemanticsReach) {
        if let Self::Layout(node) = self {
            node.keep_semantics_reach(reach);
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

    // Places the node as a layout root at the origin.
    pub(super) fn place_root(&self, context: &AppContext) {
        self.parts().layout_state().place_child(
            self.id(),
            ChildPlacement::default(),
            None,
            context,
        );
    }

    // Places the node again where `placer` last placed it.
    pub(super) fn stay_placed(&self, placer: NodeId, context: &AppContext) {
        let state = self.parts().layout_state();
        let position = state.position();
        state.place(self.id(), position, Some(placer), context);
    }
}

#[inline]
pub(super) fn live_layout_node(
    applier: &MemoryApplier,
    node_id: NodeId,
) -> Option<LiveLayoutNode<'_>> {
    live_layout_node_with_generation(applier, node_id).map(|(live, _)| live)
}

#[inline(never)]
pub(super) fn live_layout_node_with_generation(
    applier: &MemoryApplier,
    node_id: NodeId,
) -> Option<(LiveLayoutNode<'_>, u32)> {
    let (node, generation) = applier.node_ref_with_generation(node_id).ok()?;
    let node: &dyn std::any::Any = node;
    let live = if let Some(node) = node.downcast_ref::<LayoutNode>() {
        LiveLayoutNode::Layout(node)
    } else {
        LiveLayoutNode::Subcompose(node.downcast_ref::<SubcomposeLayoutNode>()?)
    };
    Some((live, generation))
}
