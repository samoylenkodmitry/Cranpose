// Layout modifiers of the screens that scroll.

use cranpose_foundation::{
    DelegatableNode, LayoutModifierNode, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState,
};
use cranpose_ui::{LayoutModifierMeasureResult, Measurable, Modifier, ScrollState};
use cranpose_ui_graphics::Size;
use cranpose_ui_layout::Constraints;

// Puts the first baseline of the content 40 under the top.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BaselineAt40;

#[derive(Default)]
pub(crate) struct BaselineAt40Node(NodeState);

impl DelegatableNode for BaselineAt40Node {
    fn node_state(&self) -> &NodeState {
        &self.0
    }
}

impl ModifierNode for BaselineAt40Node {
    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }

    fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
        Some(self)
    }
}

impl LayoutModifierNode for BaselineAt40Node {
    fn measure(
        &self,
        _: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> LayoutModifierMeasureResult {
        let content = measurable.measure(constraints);
        let baseline = content.alignment_lines().first_baseline();
        let size = Size {
            width: content.width(),
            height: content.height(),
        };
        LayoutModifierMeasureResult::new(size, 0.0, 40.0 - baseline.unwrap_or_default())
    }
}

impl ModifierNodeElement for BaselineAt40 {
    type Node = BaselineAt40Node;

    fn create(&self) -> BaselineAt40Node {
        BaselineAt40Node::default()
    }

    fn update(&self, _: &mut BaselineAt40Node) {}

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}

// Gives the content a width that the scroll's offset takes from, and asks for
// nothing when the offset changes. It may measure the content whole before and
// after that.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct NarrowedBy {
    pub(crate) scroll: ScrollState,
    pub(crate) between: bool,
}

impl std::hash::Hash for NarrowedBy {
    fn hash<H: std::hash::Hasher>(&self, _: &mut H) {}
}

impl std::fmt::Debug for NarrowedBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NarrowedBy")
    }
}

pub(crate) struct NarrowedByNode(NarrowedBy, NodeState);

impl DelegatableNode for NarrowedByNode {
    fn node_state(&self) -> &NodeState {
        &self.1
    }
}

impl ModifierNode for NarrowedByNode {
    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }

    fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
        Some(self)
    }
}

impl LayoutModifierNode for NarrowedByNode {
    fn measure(
        &self,
        _: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> LayoutModifierMeasureResult {
        let NarrowedBy { scroll, between } = self.0;
        let measure = |max_width| {
            measurable.measure(Constraints {
                min_width: 0.0,
                max_width,
                ..constraints
            })
        };
        let narrow = (constraints.max_width - scroll.value_non_reactive()).max(10.0);
        let content = if between {
            measure(constraints.max_width);
            measure(narrow);
            measure(constraints.max_width)
        } else {
            measure(narrow)
        };
        let size = Size {
            width: constraints.max_width,
            height: content.height(),
        };
        LayoutModifierMeasureResult::new(size, 0.0, 0.0)
    }
}

impl ModifierNodeElement for NarrowedBy {
    type Node = NarrowedByNode;

    fn create(&self) -> NarrowedByNode {
        NarrowedByNode(*self, NodeState::default())
    }

    fn update(&self, node: &mut NarrowedByNode) {
        node.0 = *self;
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}

pub(crate) fn at_40() -> Modifier {
    Modifier::with_element(BaselineAt40)
}
