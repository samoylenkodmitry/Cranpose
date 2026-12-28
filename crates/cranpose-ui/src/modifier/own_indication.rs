use cranpose_foundation::{
    DelegatableNode, DrawModifierNode, ModifierNode, ModifierNodeElement, NodeCapabilities,
    NodeState, impl_draw_node,
};

use super::{Modifier, inspector_metadata};

impl Modifier {
    /// Tells that this node shows its hover and its press by itself, as a glass
    /// that lights up under the finger does. A [`clickable`](Self::clickable)
    /// of the same node then draws no [`Indication`](crate::Indication).
    pub fn own_indication(self) -> Self {
        self.then(
            Self::with_element(OwnIndicationElement)
                .with_inspector_metadata(inspector_metadata("ownIndication", |_| {})),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct OwnIndicationElement;

impl ModifierNodeElement for OwnIndicationElement {
    type Node = OwnIndicationNode;

    fn create(&self) -> Self::Node {
        OwnIndicationNode(NodeState::new())
    }

    fn update(&self, _node: &mut Self::Node) {}

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::DRAW
    }
}

// Draws nothing. The walk over the chain looks for its type.
pub(super) struct OwnIndicationNode(NodeState);

impl DelegatableNode for OwnIndicationNode {
    fn node_state(&self) -> &NodeState {
        &self.0
    }
}

impl DrawModifierNode for OwnIndicationNode {}

impl ModifierNode for OwnIndicationNode {
    impl_draw_node!();
}
