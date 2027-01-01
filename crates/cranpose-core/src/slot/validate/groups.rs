use super::{
    super::{
        GroupKey, GroupRecord, NodeRecord, PayloadRecord, SlotTable, checked_usize_to_u32,
        runs::RunEntry,
    },
    SlotInvariantError, SlotTreeContext, anchors,
    nodes::{self, validate_group_nodes},
    payloads::{self, validate_group_payloads},
    scopes,
};
use crate::{
    AnchorId,
    collections::map::{HashMap, HashSet},
    slot::GroupSideData,
};

pub(super) struct SlotTreeView<'a> {
    pub(super) tree: SlotTreeContext,
    pub(super) groups: &'a [GroupRecord],
    pub(super) group_side: &'a GroupSideData,
    // The record at each place of the lists, `None` or a vacant record for a
    // place that no group owns.
    pub(super) payloads: Vec<Option<&'a PayloadRecord>>,
    pub(super) nodes: &'a [NodeRecord],
}

pub(super) struct ActiveSlotTreeChecks<'a> {
    table: &'a SlotTable,
    sibling_keys: HashMap<(AnchorId, GroupKey), usize>,
    payload_anchors: HashSet<crate::slot::PayloadAnchor>,
}

impl<'a> ActiveSlotTreeChecks<'a> {
    pub(super) fn new(table: &'a SlotTable) -> Self {
        Self {
            table,
            sibling_keys: HashMap::default(),
            payload_anchors: HashSet::default(),
        }
    }
}

impl SlotTreeView<'_> {
    fn invalid_parent(
        &self,
        group_index: usize,
        expected: AnchorId,
        actual: AnchorId,
    ) -> SlotInvariantError {
        SlotInvariantError::InvalidParent {
            tree: self.tree,
            group_index,
            expected,
            actual,
        }
    }

    fn bad_depth(&self, group_index: usize, expected: u32, actual: u32) -> SlotInvariantError {
        SlotInvariantError::BadDepth {
            tree: self.tree,
            group_index,
            expected,
            actual,
        }
    }

    fn bad_subtree_len(
        &self,
        group_index: usize,
        expected: u32,
        actual: u32,
    ) -> SlotInvariantError {
        SlotInvariantError::BadSubtreeLen {
            tree: self.tree,
            group_index,
            expected,
            actual,
        }
    }

    fn bad_subtree_node_count(
        &self,
        group_index: usize,
        expected: u32,
        actual: u32,
    ) -> SlotInvariantError {
        SlotInvariantError::BadSubtreeNodeCount {
            tree: self.tree,
            group_index,
            expected,
            actual,
        }
    }

    pub(super) fn payload_out_of_range(
        &self,
        group_index: usize,
        start: usize,
        len: usize,
    ) -> SlotInvariantError {
        SlotInvariantError::PayloadOutOfRange {
            tree: self.tree,
            group_index,
            start,
            len,
            payload_count: self.payloads.len(),
        }
    }

    pub(super) fn payload_count_mismatch(
        &self,
        expected: usize,
        actual: usize,
    ) -> SlotInvariantError {
        SlotInvariantError::PayloadCountMismatch {
            tree: self.tree,
            expected,
            actual,
        }
    }

    pub(super) fn node_out_of_range(
        &self,
        group_index: usize,
        start: usize,
        len: usize,
    ) -> SlotInvariantError {
        SlotInvariantError::NodeOutOfRange {
            tree: self.tree,
            group_index,
            start,
            len,
            node_count: self.nodes.len(),
        }
    }

    pub(super) fn node_count_mismatch(&self, expected: usize, actual: usize) -> SlotInvariantError {
        SlotInvariantError::NodeCountMismatch {
            tree: self.tree,
            expected,
            actual,
        }
    }

    pub(super) fn duplicate_node_id(&self, node_id: crate::NodeId) -> SlotInvariantError {
        SlotInvariantError::DuplicateNodeId {
            tree: self.tree,
            node_id,
        }
    }

    pub(super) fn node_order_mismatch(
        &self,
        node: &NodeRecord,
        previous_child_groups_before: u32,
    ) -> SlotInvariantError {
        SlotInvariantError::NodeOrderMismatch {
            tree: self.tree,
            node_id: node.id(),
            child_groups_before: self.group_side.node_child_groups_before(node),
            previous_child_groups_before,
        }
    }
}

impl SlotTreeChecks for ActiveSlotTreeChecks<'_> {
    fn before_group(
        &mut self,
        group_index: usize,
        group: &GroupRecord,
    ) -> Result<(), SlotInvariantError> {
        anchors::validate_active_group_anchor(self.table, group_index, group)
    }

    fn after_group_header(
        &mut self,
        group_index: usize,
        group: &GroupRecord,
    ) -> Result<(), SlotInvariantError> {
        if self
            .sibling_keys
            .insert(
                (
                    group.parent_anchor,
                    self.table.explicit_keys.group_key(group),
                ),
                group_index,
            )
            .is_some()
        {
            return Err(SlotInvariantError::DuplicateSiblingKey {
                parent_anchor: group.parent_anchor,
                key: self.table.explicit_keys.group_key(group),
            });
        }
        Ok(())
    }

    fn validate_payload(
        &mut self,
        _group_index: usize,
        group: &GroupRecord,
        payload_index: usize,
        payload: &PayloadRecord,
    ) -> Result<(), SlotInvariantError> {
        if !self.payload_anchors.insert(payload.anchor()) {
            return Err(SlotInvariantError::DuplicatePayloadAnchor {
                tree: SlotTreeContext::Active,
                payload_anchor: payload.anchor(),
            });
        }
        payloads::validate_active_payload_anchor(self.table, group, payload_index, payload)
    }

    fn after_payloads(
        &mut self,
        _group_index: usize,
        group: &GroupRecord,
    ) -> Result<(), SlotInvariantError> {
        scopes::validate_active_group_scope(group)
    }

    fn validate_node(
        &mut self,
        _group_index: usize,
        _group: &GroupRecord,
        node: &NodeRecord,
    ) -> Result<(), SlotInvariantError> {
        nodes::validate_active_node_lifecycle(node)
    }
}

pub(super) trait SlotTreeChecks {
    fn before_group(
        &mut self,
        _group_index: usize,
        _group: &GroupRecord,
    ) -> Result<(), SlotInvariantError> {
        Ok(())
    }

    fn after_group_header(
        &mut self,
        _group_index: usize,
        _group: &GroupRecord,
    ) -> Result<(), SlotInvariantError> {
        Ok(())
    }

    fn validate_payload(
        &mut self,
        _group_index: usize,
        _group: &GroupRecord,
        _payload_index: usize,
        _payload: &PayloadRecord,
    ) -> Result<(), SlotInvariantError> {
        Ok(())
    }

    fn after_payloads(
        &mut self,
        _group_index: usize,
        _group: &GroupRecord,
    ) -> Result<(), SlotInvariantError> {
        Ok(())
    }

    fn validate_node(
        &mut self,
        _group_index: usize,
        _group: &GroupRecord,
        _node: &NodeRecord,
    ) -> Result<(), SlotInvariantError> {
        Ok(())
    }
}

pub(super) fn validate_slot_tree(
    view: SlotTreeView<'_>,
    checks: &mut impl SlotTreeChecks,
) -> Result<(), SlotInvariantError> {
    let mut stack: Vec<(AnchorId, usize)> = Vec::new();
    let mut anchor_to_group: HashMap<AnchorId, usize> = HashMap::default();
    let mut node_ids = HashSet::default();
    let mut owned_payloads = 0usize;
    let mut owned_nodes = 0usize;

    for (index, group) in view.groups.iter().enumerate() {
        checks.before_group(index, group)?;
        anchor_to_group.insert(group.anchor, index);

        while let Some((_, end)) = stack.last() {
            if *end <= index {
                stack.pop();
            } else {
                break;
            }
        }

        let expected_parent = stack
            .last()
            .map_or(AnchorId::INVALID, |(anchor, _)| *anchor);
        if group.parent_anchor != expected_parent {
            return Err(view.invalid_parent(index, expected_parent, group.parent_anchor));
        }

        let expected_depth = checked_usize_to_u32(stack.len(), "validation group depth");
        if group.depth() != expected_depth {
            return Err(view.bad_depth(index, expected_depth, group.depth()));
        }

        let subtree_end = index
            .checked_add(group.subtree_len as usize)
            .unwrap_or_else(|| panic!("validation subtree end overflow at group {index}"));
        if subtree_end == index || subtree_end > view.groups.len() {
            return Err(view.bad_subtree_len(index, 0, group.subtree_len));
        }

        checks.after_group_header(index, group)?;

        owned_payloads += validate_group_payloads(&view, checks, index, group)?;

        checks.after_payloads(index, group)?;

        owned_nodes += validate_group_nodes(&view, checks, &mut node_ids, index, group)?;

        stack.push((group.anchor, subtree_end));
    }

    validate_record_counts(&view, owned_payloads, owned_nodes)?;
    validate_subtree_counts(&view, &anchor_to_group)
}

// No two groups own one record: each payload anchor and each node id came
// once. So equal counts say that every record has its group.
fn validate_record_counts(
    view: &SlotTreeView<'_>,
    owned_payloads: usize,
    owned_nodes: usize,
) -> Result<(), SlotInvariantError> {
    let payload_count = view.payloads.iter().flatten().count();
    if owned_payloads != payload_count {
        return Err(view.payload_count_mismatch(owned_payloads, payload_count));
    }
    let node_count = view.nodes.iter().filter(|node| !node.is_vacant()).count();
    if owned_nodes != node_count {
        return Err(view.node_count_mismatch(owned_nodes, node_count));
    }
    Ok(())
}

fn validate_subtree_counts(
    view: &SlotTreeView<'_>,
    anchor_to_group: &HashMap<AnchorId, usize>,
) -> Result<(), SlotInvariantError> {
    let mut expected_subtree_len = vec![1u32; view.groups.len()];
    let mut expected_subtree_node_count = view
        .groups
        .iter()
        .map(|group| view.group_side.node_len(group))
        .collect::<Vec<_>>();
    for index in (0..view.groups.len()).rev() {
        let parent_anchor = view.groups[index].parent_anchor;
        if !parent_anchor.is_valid() {
            continue;
        }
        let parent_index = anchor_to_group
            .get(&parent_anchor)
            .copied()
            .expect("validated parents must resolve");
        expected_subtree_len[parent_index] += expected_subtree_len[index];
        expected_subtree_node_count[parent_index] += expected_subtree_node_count[index];
    }

    for (index, group) in view.groups.iter().enumerate() {
        if group.subtree_len != expected_subtree_len[index] {
            return Err(view.bad_subtree_len(
                index,
                expected_subtree_len[index],
                group.subtree_len,
            ));
        }
        if group.subtree_node_count != expected_subtree_node_count[index] {
            return Err(view.bad_subtree_node_count(
                index,
                expected_subtree_node_count[index],
                group.subtree_node_count,
            ));
        }
    }

    Ok(())
}
