use cranpose_core::{ApplierHandle, MemoryApplier, NodeError, NodeId};

use super::{
    borrowed_tree::BorrowedTree, live_layout_node::live_layout_node_cold as live_layout_node,
};

/// Proves that revealing `target` cannot scroll any ancestor in `root`'s surface.
///
/// This follows placed parent links without building snapshots. It returns
/// `true` only after reaching `root` without finding an ancestor scroll action.
/// Missing nodes, unsupported parent paths, inactive children, other windows and
/// scroll actions return `false`; callers must use their usual reveal handling.
/// Modal eligibility and geometry are left to that handling.
pub fn can_skip_scroll_reveal_from_applier(
    applier: &ApplierHandle<MemoryApplier>,
    root: NodeId,
    target: NodeId,
) -> Result<bool, NodeError> {
    let mut tree = BorrowedTree::of(applier);
    let mut current = target;
    let mut child = None;
    for _ in 0..tree.capacity() {
        let Some(node) = live_layout_node(&tree, current).filter(|node| {
            node.state().is_placed()
                && (current == root || !node.is_window_root())
                && child.is_none_or(|child| node.contains_child(child))
        }) else {
            return Ok(false);
        };
        let parent = node.parent();
        if child.is_some() {
            let sources = node.semantics_sources();
            if tree
                .report(&sources)
                .is_some_and(|config| config.scroll_by.is_some())
            {
                return Ok(false);
            }
        }
        if current == root {
            return Ok(true);
        }
        let Some(parent) = parent else {
            return Ok(false);
        };
        let parent = match tree.get_ref(parent) {
            Ok(node) if node.is_virtual() => node.parent(),
            Ok(_) => Some(parent),
            Err(NodeError::Missing { .. }) => None,
            Err(error) => return Err(error),
        };
        let Some(parent) = parent else {
            return Ok(false);
        };
        child = Some(current);
        current = parent;
    }
    Ok(false)
}
