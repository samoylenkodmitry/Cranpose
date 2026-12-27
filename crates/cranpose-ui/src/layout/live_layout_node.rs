//! A node of the layout tree, a layout node or a subcompose node, read
//! through one type.

use std::rc::Rc;

use cranpose_core::{MemoryApplier, Node, NodeId};
use cranpose_foundation::{SemanticsReach, SemanticsSources};

use super::layout_child_measure_state::InParent;
use crate::{
    modifier::{ModifierChainHandle, Point, TranslatedContentContextNode},
    render_state::AppContext,
    subcompose_layout::SubcomposeLayoutNode,
    widgets::nodes::{ChildPlacement, LayoutNode, LayoutParts, LayoutState, NodeCache},
};

pub(super) enum LiveLayoutNode<'a> {
    Layout(&'a LayoutNode),
    Subcompose(&'a SubcomposeLayoutNode),
}

impl LiveLayoutNode<'_> {
    #[inline]
    pub(super) fn state(&self) -> LayoutState {
        match self {
            Self::Layout(node) => node.layout_state(),
            Self::Subcompose(node) => node.layout_state(),
        }
    }

    #[inline]
    pub(super) fn id(&self) -> Option<NodeId> {
        match self {
            Self::Layout(node) => node.node_id(),
            Self::Subcompose(node) => node.id(),
        }
    }

    #[inline]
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

    // Reads the node that translates the content of a scroll container.
    pub(super) fn scrolled_content<R>(
        &self,
        read: impl Fn(&TranslatedContentContextNode) -> R,
    ) -> Option<R> {
        match self {
            Self::Layout(node) => {
                TranslatedContentContextNode::read_from(node.modifier_chain(), read)
            }
            Self::Subcompose(node) => node
                .with_modifier_chain(|chain| TranslatedContentContextNode::read_from(chain, read)),
        }
    }

    #[inline]
    pub(super) fn is_window_root(&self) -> bool {
        matches!(self, Self::Layout(node) if node.is_window_root())
    }

    pub(super) fn extend_children(&self, out: &mut Vec<NodeId>) {
        match self {
            Self::Layout(node) => node.extend_children_into(out),
            Self::Subcompose(node) => node.with_active_children(|ids| out.extend_from_slice(ids)),
        }
    }

    pub(super) fn for_each_child(&self, mut visit: impl FnMut(NodeId)) {
        match self {
            Self::Layout(node) => node.children().iter().for_each(visit),
            Self::Subcompose(node) => {
                node.with_active_children(|ids| ids.iter().copied().for_each(&mut visit));
            }
        }
    }

    pub(super) fn contains_child(&self, child: NodeId) -> bool {
        match self {
            Self::Layout(node) => node.contains_child(child),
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
    #[inline]
    pub(super) fn is_virtual(&self) -> bool {
        matches!(self, Self::Layout(node) if Node::is_virtual(*node))
    }

    #[inline]
    pub(super) fn parts(&self) -> &Rc<LayoutParts> {
        match self {
            Self::Layout(node) => node.layout_parts(),
            Self::Subcompose(node) => node.layout_parts(),
        }
    }

    // The node's measurement cache, which holds its layout flags.
    #[inline]
    pub(super) fn cache(&self) -> &NodeCache {
        self.parts().cache()
    }

    #[inline]
    pub(super) fn is_placed(&self) -> bool {
        self.parts().layout_state().is_placed()
    }

    // Whether the parent's last measure placed the node.
    #[inline]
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
    #[inline]
    pub(super) fn keep_in_parent(&self) {
        self.parts().record().settle(
            InParent::Placed,
            super::layout_child_measure_state::ReadIntrinsicsCarry::Fresh.flag_mask(),
        );
    }

    #[inline]
    pub(super) fn parent_data(&self) -> crate::modifier::SharedParentData {
        match self {
            Self::Layout(node) => node.parent_data(),
            Self::Subcompose(node) => node.parent_data(),
        }
    }

    // Places the node where `placer` placed it with `at`.
    #[inline]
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
}

#[inline]
pub(super) fn live_layout_node(
    applier: &MemoryApplier,
    node_id: NodeId,
) -> Option<LiveLayoutNode<'_>> {
    if let Some(node) = applier.typed_ref::<LayoutNode>(node_id) {
        return Some(LiveLayoutNode::Layout(node));
    }
    live_subcompose_layout_node(applier, node_id)
}

#[cold]
#[inline(never)]
pub(super) fn live_subcompose_layout_node(
    applier: &MemoryApplier,
    node_id: NodeId,
) -> Option<LiveLayoutNode<'_>> {
    applier
        .typed_ref::<SubcomposeLayoutNode>(node_id)
        .map(LiveLayoutNode::Subcompose)
}

// Shared out-of-line lookup for cold callers so their code stays small.
#[inline(never)]
pub(super) fn live_layout_node_cold(
    applier: &MemoryApplier,
    node_id: NodeId,
) -> Option<LiveLayoutNode<'_>> {
    live_layout_node(applier, node_id)
}

#[inline]
pub(super) fn live_layout_node_with_generation(
    applier: &MemoryApplier,
    node_id: NodeId,
) -> Option<(LiveLayoutNode<'_>, u32)> {
    if let Some((node, generation)) = applier.typed_ref_with_generation::<LayoutNode>(node_id) {
        return Some((LiveLayoutNode::Layout(node), generation));
    }
    live_subcompose_layout_node_with_generation(applier, node_id)
}

#[cold]
#[inline(never)]
pub(super) fn live_subcompose_layout_node_with_generation(
    applier: &MemoryApplier,
    node_id: NodeId,
) -> Option<(LiveLayoutNode<'_>, u32)> {
    applier
        .typed_ref_with_generation::<SubcomposeLayoutNode>(node_id)
        .map(|(node, generation)| (LiveLayoutNode::Subcompose(node), generation))
}
