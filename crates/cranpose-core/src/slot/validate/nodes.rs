use super::{
    super::{GroupRecord, NodeLifecycle, NodeRecord, runs::RunEntry},
    SlotInvariantError,
    groups::{SlotTreeChecks, SlotTreeView},
};
use crate::{NodeId, collections::map::HashSet};

pub(super) fn validate_group_nodes(
    view: &SlotTreeView<'_>,
    checks: &mut impl SlotTreeChecks,
    node_ids: &mut HashSet<NodeId>,
    group_index: usize,
    group: &GroupRecord,
) -> Result<usize, SlotInvariantError> {
    let node_start = group.node_start as usize;
    let node_len = view.group_side.node_len(group) as usize;
    if node_len == 0 {
        return Ok(0);
    }
    let Some(nodes) = view
        .nodes
        .get(node_start..node_start.saturating_add(node_len))
        .filter(|nodes| !nodes.iter().any(|node| node.is_vacant()))
    else {
        return Err(view.node_out_of_range(group_index, node_start, node_len));
    };

    let mut previous_child_groups_before = 0;
    for node in nodes {
        if !node_ids.insert(node.id()) {
            return Err(view.duplicate_node_id(node.id()));
        }
        let child_groups_before = view.group_side.node_child_groups_before(node);
        if child_groups_before < previous_child_groups_before {
            return Err(view.node_order_mismatch(node, previous_child_groups_before));
        }
        previous_child_groups_before = child_groups_before;
        checks.validate_node(group_index, group, node)?;
    }

    Ok(node_len)
}

pub(super) fn validate_active_node_lifecycle(node: &NodeRecord) -> Result<(), SlotInvariantError> {
    if node.lifecycle() == NodeLifecycle::Active {
        return Ok(());
    }

    Err(SlotInvariantError::NodeLifecycleMismatch {
        node_id: node.id(),
        expected: NodeLifecycle::Active,
        actual: node.lifecycle(),
    })
}
