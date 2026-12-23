// Binds a parent's child records to the children in the applier before a
// measure or intrinsic pass.

use std::rc::Rc;

use cranpose_core::{MemoryApplier, Node, NodeId};
use smallvec::SmallVec;

use super::{ChildPass, DeferredParentDataDrop, LayoutChildBinding, LayoutChildren};
use crate::{
    layout::LayoutBuilderState,
    subcompose_layout::SubcomposeLayoutNode,
    widgets::nodes::{LayoutNode, LayoutParts, PackedChildId},
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the bind of a parent's child records in their file"
)]
impl LayoutBuilderState {
    pub(in crate::layout) fn bind_layout_children(
        &self,
        applier: &MemoryApplier,
        (node_id, parts): (NodeId, &Rc<LayoutParts>),
        child_ids: &[PackedChildId],
        pass: ChildPass,
        dropped_data: &mut DeferredParentDataDrop,
    ) {
        let mut runtime_state = parts.runtime_state().borrow_mut();
        let Some(children) =
            runtime_state.bind_children(node_id, pass, child_ids.len(), dropped_data)
        else {
            return;
        };
        let mut list = children.list.borrow_mut();
        let had_children = !list.is_empty();
        let mut bound = 0;
        if had_children {
            let shared_len = child_ids.len().min(list.len());
            while bound < shared_len
                && LayoutChildren::rebind_unchanged(
                    children,
                    &list,
                    bound,
                    child_ids[bound].id(),
                    self,
                )
            {
                bound += 1;
            }
            if bound == child_ids.len() && bound == list.len() {
                return;
            }
        }
        let mut layout_nodes = applier.typed_nodes::<LayoutNode>();
        for child in &child_ids[bound..] {
            let child_id = child.id();
            if had_children
                && LayoutChildren::rebind_unchanged(children, &list, bound, child_id, self)
            {
                bound += 1;
                continue;
            }
            if let Some(child_node) = layout_nodes.get(child_id) {
                LayoutChildren::bind(
                    (children, parts),
                    &mut list,
                    (bound, child_id),
                    LayoutChildBinding {
                        parts: child_node.layout_parts(),
                        layout_node: true,
                        parent_data: child_node.parent_data(),
                        dirty: child_node.needs_layout() || child_node.needs_measure(),
                        descendant_dirty: Node::descendant_needs_layout(child_node),
                    },
                    self,
                    dropped_data,
                );
                bound += 1;
            } else if self.bind_non_layout_child(
                applier,
                (children, parts),
                &mut list,
                (bound, child_id),
                dropped_data,
            ) {
                bound += 1;
            }
        }
        if had_children {
            LayoutChildren::truncate_list(children, &mut list, bound, dropped_data);
        }
    }

    #[cold]
    #[inline(never)]
    fn bind_non_layout_child(
        &self,
        applier: &MemoryApplier,
        (children, parent_parts): (&Rc<LayoutChildren>, &Rc<LayoutParts>),
        list: &mut SmallVec<[Rc<LayoutParts>; 2]>,
        child: (usize, NodeId),
        dropped_data: &mut DeferredParentDataDrop,
    ) -> bool {
        let Some(child_node) = applier.typed_ref::<SubcomposeLayoutNode>(child.1) else {
            return false;
        };
        LayoutChildren::bind(
            (children, parent_parts),
            list,
            child,
            LayoutChildBinding {
                parts: child_node.layout_parts(),
                layout_node: false,
                parent_data: child_node.parent_data(),
                dirty: child_node.needs_layout() || child_node.needs_measure(),
                descendant_dirty: Node::descendant_needs_layout(child_node),
            },
            self,
            dropped_data,
        );
        true
    }
}
