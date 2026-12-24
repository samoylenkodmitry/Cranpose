use cranpose_core::{ApplierHandle, MemoryApplier, NodeId};
use cranpose_foundation::SemanticsConfiguration;

use super::{borrowed_tree::BorrowedTree, live_layout_node::live_layout_node};

/// The semantics that the modifiers of `node_id` report, or `None` where they
/// report nothing or the tree holds no such layout node.
///
/// The recorders of the node run while nothing borrows the tree.
pub fn node_semantics_from_applier(
    applier: &ApplierHandle<MemoryApplier>,
    node_id: NodeId,
) -> Option<SemanticsConfiguration> {
    let mut tree = BorrowedTree::of(applier);
    let sources = live_layout_node(&tree, node_id)?.semantics_sources();
    tree.report(&sources)
}
