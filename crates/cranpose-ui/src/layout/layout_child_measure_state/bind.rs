// Binds a parent's child records to the children in the applier before a
// measure or intrinsic pass.

use cranpose_core::{MemoryApplier, Node, NodeId, PackedNodeId};

use super::{ChildPass, DeferredParentDataDrop, LayoutChildBinding};
use crate::{
    layout::{LayoutBuilderState, LayoutRuntimeState},
    subcompose_layout::SubcomposeLayoutNode,
    widgets::nodes::{LayoutNode, LayoutParts},
};

// The children of a node after `LayoutRuntimeState::rebind_children`.
#[derive(Clone, Copy)]
pub(in crate::layout) enum ReboundChildren {
    // The node has none, and holds no record of one.
    None,
    // Each record holds, and is bound for the pass.
    All,
    // The records of so many first children are: `bind_changed_children`
    // binds the rest.
    First(usize),
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the bind of a parent's child records in their file"
)]
impl LayoutRuntimeState {
    // Binds the records of `children` for a pass, from the first on, while
    // they hold.
    #[inline]
    pub(in crate::layout) fn rebind_children(
        &self,
        node: &LayoutNode,
        pass: (ChildPass, &LayoutBuilderState),
    ) -> ReboundChildren {
        let Some(list) = self.children.as_deref() else {
            return if node.children.is_empty() {
                ReboundChildren::None
            } else {
                ReboundChildren::First(0)
            };
        };
        let holder = node.packed_node_id();
        if holder == PackedNodeId::NONE {
            return ReboundChildren::First(0);
        }
        let bound = list.rebind_first(holder, &node.children, pass);
        if bound < node.children.len() || bound < list.as_slice().len() {
            ReboundChildren::First(bound)
        } else if bound == 0 {
            ReboundChildren::None
        } else {
            ReboundChildren::All
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the bind of a parent's child records in their file"
)]
impl LayoutBuilderState {
    // Binds the children of node `node_id` from the one at `bound` on, the
    // first whose record does not hold, and lets go of those that left. Out
    // of line: the records of nearly all parents hold.
    #[inline(never)]
    pub(in crate::layout) fn bind_changed_children(
        &self,
        applier: &MemoryApplier,
        (node_id, parts): (NodeId, &LayoutParts),
        mut bound: usize,
        kind: ChildPass,
        dropped_data: &mut DeferredParentDataDrop,
    ) {
        let Some(parent) = applier.typed_ref::<LayoutNode>(node_id) else {
            return;
        };
        let holder = PackedNodeId::new(Some(node_id));
        let mut runtime_state = parts.runtime_state().borrow_mut();
        let Some(list) =
            runtime_state.children_for_pass(holder, parent.children.len(), dropped_data)
        else {
            return;
        };
        let mut layout_nodes = applier.typed_nodes::<LayoutNode>();
        let mut subcompose_nodes = None;
        for child_id in parent.children.iter().skip(bound) {
            if !list.rebind_unchanged(holder, (bound, child_id), (kind, self)) {
                let binding = if let Some(node) = layout_nodes.get(child_id) {
                    layout_node_binding(node)
                } else if let Some(node) = subcompose_nodes
                    .get_or_insert_with(|| applier.typed_nodes::<SubcomposeLayoutNode>())
                    .get(child_id)
                {
                    subcompose_node_binding(node)
                } else {
                    continue;
                };
                list.bind(
                    holder,
                    (bound, child_id),
                    binding,
                    (kind, self),
                    dropped_data,
                );
            }
            bound += 1;
        }
        list.truncate(holder, bound, dropped_data);
    }
}

#[inline]
fn layout_node_binding(node: &LayoutNode) -> LayoutChildBinding<'_> {
    LayoutChildBinding {
        parts: node.layout_parts(),
        layout_node: true,
        parent_data: node.parent_data(),
        dirty: node.needs_layout() || node.needs_measure(),
        descendant_dirty: Node::descendant_needs_layout(node),
    }
}

#[inline]
fn subcompose_node_binding(node: &SubcomposeLayoutNode) -> LayoutChildBinding<'_> {
    LayoutChildBinding {
        parts: node.layout_parts(),
        layout_node: false,
        parent_data: node.parent_data(),
        dirty: node.needs_layout() || node.needs_measure(),
        descendant_dirty: Node::descendant_needs_layout(node),
    }
}
