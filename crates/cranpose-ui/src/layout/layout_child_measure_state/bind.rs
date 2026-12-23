// Binds a parent's child records to the children in the applier before a
// measure or intrinsic pass.

use std::rc::Rc;

use cranpose_core::{MemoryApplier, Node, NodeId, TypedNodes};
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
        let mut rest = &child_ids[bound..];
        while let Some((child, tail)) = rest.split_first() {
            let child_id = child.id();
            if had_children
                && LayoutChildren::rebind_unchanged(children, &list, bound, child_id, self)
            {
                bound += 1;
                rest = tail;
                continue;
            }
            if let Some(child_node) = layout_nodes.get(child_id) {
                bind_layout_node(
                    (children, parts),
                    &mut list,
                    (bound, child_id),
                    child_node,
                    self,
                    dropped_data,
                );
                bound += 1;
                rest = tail;
            } else {
                bound = self.bind_remaining_with_subcompose(
                    applier,
                    &mut layout_nodes,
                    (children, parts),
                    &mut list,
                    (rest, bound, had_children),
                    dropped_data,
                );
                break;
            }
        }
        if had_children {
            LayoutChildren::truncate_list(children, &mut list, bound, dropped_data);
        }
    }

    #[cold]
    #[inline(never)]
    fn bind_remaining_with_subcompose(
        &self,
        applier: &MemoryApplier,
        layout_nodes: &mut TypedNodes<'_, LayoutNode>,
        (children, parent_parts): (&Rc<LayoutChildren>, &Rc<LayoutParts>),
        list: &mut SmallVec<[Rc<LayoutParts>; 2]>,
        (remaining, mut bound, had_children): (&[PackedChildId], usize, bool),
        dropped_data: &mut DeferredParentDataDrop,
    ) -> usize {
        let mut subcompose_nodes = applier.typed_nodes::<SubcomposeLayoutNode>();
        for child in remaining {
            let child_id = child.id();
            if had_children
                && LayoutChildren::rebind_unchanged(children, list, bound, child_id, self)
            {
                bound += 1;
                continue;
            }
            if let Some(child_node) = subcompose_nodes.get(child_id) {
                bind_subcompose_node(
                    (children, parent_parts),
                    list,
                    (bound, child_id),
                    child_node,
                    self,
                    dropped_data,
                );
                bound += 1;
            } else if let Some(child_node) = layout_nodes.get(child_id) {
                bind_layout_node(
                    (children, parent_parts),
                    list,
                    (bound, child_id),
                    child_node,
                    self,
                    dropped_data,
                );
                bound += 1;
            }
        }
        bound
    }
}

#[inline]
fn bind_layout_node(
    parent: (&Rc<LayoutChildren>, &Rc<LayoutParts>),
    list: &mut SmallVec<[Rc<LayoutParts>; 2]>,
    child: (usize, NodeId),
    node: &LayoutNode,
    pass: &LayoutBuilderState,
    dropped_data: &mut DeferredParentDataDrop,
) {
    LayoutChildren::bind(
        parent,
        list,
        child,
        LayoutChildBinding {
            parts: node.layout_parts(),
            layout_node: true,
            parent_data: node.parent_data(),
            dirty: node.needs_layout() || node.needs_measure(),
            descendant_dirty: Node::descendant_needs_layout(node),
        },
        pass,
        dropped_data,
    );
}

#[inline]
fn bind_subcompose_node(
    parent: (&Rc<LayoutChildren>, &Rc<LayoutParts>),
    list: &mut SmallVec<[Rc<LayoutParts>; 2]>,
    child: (usize, NodeId),
    node: &SubcomposeLayoutNode,
    pass: &LayoutBuilderState,
    dropped_data: &mut DeferredParentDataDrop,
) {
    LayoutChildren::bind(
        parent,
        list,
        child,
        LayoutChildBinding {
            parts: node.layout_parts(),
            layout_node: false,
            parent_data: node.parent_data(),
            dirty: node.needs_layout() || node.needs_measure(),
            descendant_dirty: Node::descendant_needs_layout(node),
        },
        pass,
        dropped_data,
    );
}
