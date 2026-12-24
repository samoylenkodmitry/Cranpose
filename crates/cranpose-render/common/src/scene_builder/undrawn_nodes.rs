//! The dirty nodes of an update that the store holds no record of.

use std::any::Any;

use cranpose_core::{MemoryApplier, NodeId, collections::map::HashMap};
use cranpose_ui::SubcomposeLayoutNode;

use super::{GraphChanges, GraphRebuildReason, dirty_order::DirtyOrder, update_named_nodes};
use crate::{NodeUpdate, scene_store::SceneStore};

// Lowers each of `nodes`, which the store holds no record of, as of a node
// placed again, with the nearest node above it that the store draws. Out of
// line in a page: few updates name such a node.
#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn update_nodes_without_record(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    root: NodeId,
    nodes: &mut HashMap<NodeId, NodeUpdate>,
    (order, ancestors): (&mut DirtyOrder, &mut Vec<NodeId>),
) -> Result<GraphChanges, GraphRebuildReason> {
    name_drawn_ancestors(applier, store, root, nodes, ancestors);
    if nodes.is_empty() {
        return Ok(GraphChanges::default());
    }
    order.refill(nodes.keys().copied());
    let changes = update_named_nodes(applier, store, nodes, order)?;
    nodes.retain(|&node, _| store.has_node(node) || is_drawn(applier, root, node));
    if nodes.is_empty() {
        Ok(changes)
    } else {
        Err(GraphRebuildReason::UnmatchedDirtyNodes(nodes.len()))
    }
}

// Names in place of each node in `nodes` that the store holds no record of
// the nearest node above it that the store draws, with new content, and
// drops those that draw nothing: a subcompose node above keeps them inactive,
// or they left the tree of `root` after they were named. `ancestors` is room
// for the nodes named.
fn name_drawn_ancestors(
    applier: &mut MemoryApplier,
    store: &SceneStore,
    root: NodeId,
    nodes: &mut HashMap<NodeId, NodeUpdate>,
    ancestors: &mut Vec<NodeId>,
) {
    ancestors.clear();
    nodes.retain(|&node, _| {
        if store.has_node(node) {
            return true;
        }
        match climb(applier, node, |above| {
            above == root || store.has_node(above)
        }) {
            ClimbEnd::Stop(ancestor) => {
                let drawn = store.has_node(ancestor);
                if drawn {
                    ancestors.push(ancestor);
                }
                !drawn
            }
            ClimbEnd::Inactive => false,
            ClimbEnd::Top => node == root,
        }
    });
    for &ancestor in ancestors.iter() {
        nodes.insert(ancestor, NodeUpdate::Content);
    }
}

fn is_drawn(applier: &MemoryApplier, root: NodeId, node: NodeId) -> bool {
    node == root
        || matches!(
            climb(applier, node, |above| above == root),
            ClimbEnd::Stop(_)
        )
}

// Where a climb from a node through the nodes above it ended.
enum ClimbEnd {
    // At the node the climb's `stop` picked.
    Stop(NodeId),
    // Under a subcompose node that keeps the node the climb came from among
    // its inactive children.
    Inactive,
    // Past the top.
    Top,
}

// Climbs from `node` through the nodes above it that are not virtual, up to
// the first that `stop` picks.
fn climb(applier: &MemoryApplier, node: NodeId, stop: impl Fn(NodeId) -> bool) -> ClimbEnd {
    let mut child = node;
    let mut current = node;
    while let Some(parent) = applier
        .get_ref(current)
        .ok()
        .and_then(cranpose_core::Node::parent)
    {
        let Ok(parent_node) = applier.get_ref(parent) else {
            return ClimbEnd::Top;
        };
        current = parent;
        if parent_node.is_virtual() {
            continue;
        }
        let parent_node: &dyn Any = parent_node;
        if let Some(subcompose) = parent_node.downcast_ref::<SubcomposeLayoutNode>()
            && !subcompose.with_active_children(|children| children.contains(&child))
        {
            return ClimbEnd::Inactive;
        }
        if stop(parent) {
            return ClimbEnd::Stop(parent);
        }
        child = parent;
    }
    ClimbEnd::Top
}
