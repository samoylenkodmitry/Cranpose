// Binds a parent's child records to the children in the applier before a
// measure or intrinsic pass.

use std::rc::Rc;

use cranpose_core::{MemoryApplier, Node, NodeError, NodeId};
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
        applier: &mut MemoryApplier,
        (node_id, parts): (NodeId, &Rc<LayoutParts>),
        child_ids: &[PackedChildId],
        pass: ChildPass,
        dropped_data: &mut DeferredParentDataDrop,
    ) -> Result<(), NodeError> {
        let mut runtime_state = parts.runtime_state().borrow_mut();
        let Some(children) =
            runtime_state.bind_children(node_id, pass, child_ids.len(), dropped_data)
        else {
            return Ok(());
        };
        let mut list = children.list.borrow_mut();
        let mut bound = 0;
        for child in child_ids {
            if self.bind_layout_child(
                applier,
                (children, parts),
                &mut list,
                (bound, child.id()),
                dropped_data,
            )? {
                bound += 1;
            }
        }
        LayoutChildren::truncate_list(children, &mut list, bound, dropped_data);
        Ok(())
    }

    fn bind_layout_child(
        &self,
        applier: &mut MemoryApplier,
        (children, parent_parts): (&Rc<LayoutChildren>, &Rc<LayoutParts>),
        list: &mut SmallVec<[Rc<LayoutParts>; 2]>,
        (position, child_id): (usize, NodeId),
        dropped_data: &mut DeferredParentDataDrop,
    ) -> Result<bool, NodeError> {
        if LayoutChildren::rebind_unchanged(children, list, position, child_id, self) {
            return Ok(true);
        }
        let bound = applier.with_node::<LayoutNode, _>(child_id, |child| {
            LayoutChildren::bind(
                (children, parent_parts),
                list,
                (position, child_id),
                LayoutChildBinding {
                    parts: child.layout_parts(),
                    layout_node: true,
                    parent_data: child.parent_data(),
                    dirty: child.needs_layout() || child.needs_measure(),
                    descendant_dirty: Node::descendant_needs_layout(child),
                },
                self,
                dropped_data,
            );
        });
        match bound {
            Ok(()) => Ok(true),
            Err(NodeError::TypeMismatch { .. }) => {
                match applier.with_node::<SubcomposeLayoutNode, _>(child_id, |child| {
                    LayoutChildren::bind(
                        (children, parent_parts),
                        list,
                        (position, child_id),
                        LayoutChildBinding {
                            parts: child.layout_parts(),
                            layout_node: false,
                            parent_data: child.parent_data(),
                            dirty: child.needs_layout() || child.needs_measure(),
                            descendant_dirty: Node::descendant_needs_layout(child),
                        },
                        self,
                        dropped_data,
                    );
                }) {
                    Ok(()) => Ok(true),
                    Err(NodeError::TypeMismatch { .. } | NodeError::Missing { .. }) => Ok(false),
                    Err(err) => Err(err),
                }
            }
            Err(NodeError::Missing { .. }) => Ok(false),
            Err(err) => Err(err),
        }
    }
}
