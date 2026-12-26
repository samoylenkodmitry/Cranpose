// Syncs a parent's child records to the children in the applier when the
// parent's child list changed or holds a non-layout child.

use cranpose_core::{MemoryApplier, Node};

use super::{DeferredParentDataDrop, LayoutChildBinding};
use crate::{
    layout::LayoutRuntimeState,
    subcompose_layout::SubcomposeLayoutNode,
    widgets::nodes::{LayoutNode, LayoutParts},
};

// Syncs the child parts list of `parent` into `runtime_state`, binding only
// entries that changed and clearing `CHILDREN_DIRTY_BIT` when every child is a
// live `LayoutNode` and the parent is non-virtual.
pub(in crate::layout) fn sync_layout_children_into(
    applier: &MemoryApplier,
    parent: &LayoutNode,
    parts: &LayoutParts,
    runtime_state: &mut LayoutRuntimeState,
    dropped_data: &mut DeferredParentDataDrop,
) {
    let Some(list) = runtime_state.children_for_pass(parent.children_len(), dropped_data) else {
        parts.cache().clear_has_children();
        if !Node::is_virtual(parent) {
            parts.cache().clear_children_dirty();
        }
        return;
    };
    let mut layout_nodes = applier.typed_nodes::<LayoutNode>();
    let mut subcompose_nodes = None;
    let mut bound = 0usize;
    let mut all_layout_children = true;
    for child_id in parent.children() {
        if !list.is_still_bound((bound, child_id)) {
            let binding = if let Some(node) = layout_nodes.get(child_id) {
                layout_node_binding(node)
            } else if let Some(node) = subcompose_nodes
                .get_or_insert_with(|| applier.typed_nodes::<SubcomposeLayoutNode>())
                .get(child_id)
            {
                all_layout_children = false;
                subcompose_node_binding(node)
            } else {
                all_layout_children = false;
                continue;
            };
            list.bind((bound, child_id), binding, dropped_data);
        }
        bound += 1;
    }
    list.truncate(bound, dropped_data);
    if bound > 0 {
        parts.cache().mark_has_children();
    } else {
        parts.cache().clear_has_children();
    }
    if all_layout_children && !Node::is_virtual(parent) {
        parts.cache().clear_children_dirty();
    }
}

#[inline]
fn layout_node_binding(node: &LayoutNode) -> LayoutChildBinding<'_> {
    LayoutChildBinding {
        parts: node.layout_parts(),
        layout_node: true,
        parent_data: node.parent_data(),
    }
}

#[inline]
fn subcompose_node_binding(node: &SubcomposeLayoutNode) -> LayoutChildBinding<'_> {
    LayoutChildBinding {
        parts: node.layout_parts(),
        layout_node: false,
        parent_data: node.parent_data(),
    }
}
