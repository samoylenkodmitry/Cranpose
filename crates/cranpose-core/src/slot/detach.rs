use super::{
    CheckedU32Delta, ChildCursor, DetachedSubtree, GroupKey, GroupRecord, GroupSideData, SlotTable,
    SlotWriteSessionState, SubtreeRange, checked_u32_delta, checked_usize_to_i64,
};
use crate::{AnchorId, Applier, NodeError, NodeId, remove_child_and_cleanup_now};

impl SlotTable {
    fn flush_group_index_refresh_from(&mut self, start: Option<usize>) {
        if let Some(start) = start {
            self.refresh_group_indexes_from(start);
        }
    }

    fn detach_range(&mut self, range: SubtreeRange) -> Vec<GroupRecord> {
        self.groups.drain(range.as_range()).collect::<Vec<_>>()
    }

    pub(in crate::slot) fn subtree_restore_ready(
        &self,
        cursor: ChildCursor,
        key: GroupKey,
        subtree: &DetachedSubtree,
    ) -> bool {
        if !self.child_cursor_boundary_is_valid(cursor) {
            log::error!(
                "slot table rejected detached subtree restore for invalid child cursor parent={:?} index={}",
                cursor.parent(),
                cursor.index()
            );
            return false;
        }
        let Some(root) = subtree.groups.first() else {
            log::error!("slot table rejected empty detached subtree restore");
            return false;
        };
        let root_key = subtree.group_side.group_key(root);
        if root_key != key {
            log::error!(
                "slot table rejected detached subtree restore for root key mismatch: expected {key:?}, actual {root_key:?}"
            );
            return false;
        }
        #[cfg(any(test, debug_assertions))]
        if let Err(error) = subtree.validate_detached() {
            log::error!("slot table rejected invalid detached subtree restore: {error:?}");
            return false;
        }
        if root.parent_anchor.is_valid() {
            log::error!(
                "slot table rejected detached subtree restore with attached root parent {:?}",
                root.parent_anchor
            );
            return false;
        }
        if let Some(node) = subtree.nodes.iter().find(|node| {
            !matches!(
                node.lifecycle(),
                super::NodeLifecycle::Active | super::NodeLifecycle::RetainedDetached
            )
        }) {
            log::error!(
                "slot table rejected detached subtree restore with invalid node lifecycle for node {}: {:?}",
                node.id(),
                node.lifecycle()
            );
            return false;
        }
        for group in &subtree.groups {
            if !self.anchors.is_detached(group.anchor) {
                log::error!(
                    "slot table rejected detached subtree restore because group anchor {:?} is not detached",
                    group.anchor
                );
                return false;
            }
        }
        for payload in &subtree.payloads {
            if !self.payload_anchors.is_detached(payload.anchor()) {
                log::error!(
                    "slot table rejected detached subtree restore because payload anchor {:?} is not detached",
                    payload.anchor()
                );
                return false;
            }
        }
        let restored_group_count = subtree.groups.len();
        let restored_subtree_len_usize = root.subtree_len as usize;
        let restored_subtree_node_count_usize = root.subtree_node_count as usize;
        if restored_subtree_len_usize != restored_group_count {
            log::error!(
                "slot table rejected detached subtree restore with root span {restored_subtree_len_usize} over {restored_group_count} stored groups"
            );
            return false;
        }
        if restored_subtree_node_count_usize != subtree.nodes.len() {
            log::error!(
                "slot table rejected detached subtree restore with root node count {} over {} stored nodes",
                restored_subtree_node_count_usize,
                subtree.nodes.len()
            );
            return false;
        }
        true
    }

    fn detach_subtree_at_index_internal(
        &mut self,
        root_index: usize,
        refresh_indexes: bool,
    ) -> DetachedSubtree {
        self.flush_stale_group_indexes();
        let root_parent_anchor = self.groups[root_index].parent_anchor;
        let Some(removed_group_range) = self.group_subtree_range_at_index(root_index) else {
            log::error!(
                "slot table rejected detached subtree extraction at group index {root_index}: its stored span lies outside the active groups"
            );
            return DetachedSubtree {
                groups: Vec::new(),
                group_side: GroupSideData::default(),
                payloads: Vec::new(),
                nodes: Vec::new(),
            };
        };
        let root_subtree_len = removed_group_range.len();
        let root_subtree_node_count = self.groups[root_index].subtree_node_count;
        let mut removed_groups = self.detach_range(removed_group_range);
        let Some(detached_root_depth) = removed_groups.first().map(GroupRecord::depth) else {
            log::error!("slot table detached an empty subtree for group index {root_index}");
            return DetachedSubtree {
                groups: removed_groups,
                group_side: GroupSideData::default(),
                payloads: Vec::new(),
                nodes: Vec::new(),
            };
        };
        for group in &mut removed_groups {
            let shifted = group.depth().checked_sub(detached_root_depth).unwrap_or_else(|| {
                log::error!(
                    "slot table repaired detached subtree group depth below root depth during detach"
                );
                0
            });
            group.set_depth(shifted);
        }
        removed_groups[0].parent_anchor = AnchorId::INVALID;
        let removed_payloads = self.detach_payloads_for_groups(root_index, &mut removed_groups);
        let mut removed_nodes = self.detach_nodes_for_groups(root_index, &mut removed_groups);
        self.clear_group_indexes(&removed_groups);
        let mut removed_side = self
            .group_side
            .take_for_groups(&removed_groups, &removed_nodes);
        removed_side.spill_node_sources(&mut removed_nodes, &self.source_interner);
        if refresh_indexes {
            self.refresh_group_indexes_from(root_index);
        }

        self.adjust_ancestor_group_spans(
            root_parent_anchor,
            -checked_usize_to_i64(root_subtree_len, "detached subtree length"),
            -i64::from(root_subtree_node_count),
        );

        let subtree = DetachedSubtree {
            groups: removed_groups,
            group_side: removed_side,
            payloads: removed_payloads,
            nodes: removed_nodes,
        };
        #[cfg(any(test, debug_assertions))]
        subtree
            .validate_detached()
            .expect("detached subtree must validate after detach");
        #[cfg(any(test, debug_assertions))]
        if refresh_indexes {
            self.debug_assert_valid_after("detach_subtree");
        }
        subtree
    }

    pub(in crate::slot) fn detach_subtrees_at_cursor(
        &mut self,
        cursor: ChildCursor,
    ) -> Vec<DetachedSubtree> {
        let mut detached = Vec::new();
        let dirty_start = self
            .direct_child_anchor_at_cursor(cursor)
            .is_some()
            .then(|| cursor.index());
        self.detach_children_at_cursor_into(cursor, &mut detached);
        self.flush_group_index_refresh_from(dirty_start);
        #[cfg(any(test, debug_assertions))]
        if !detached.is_empty() {
            self.debug_assert_valid_after("detach_subtrees_at_cursor");
        }
        detached
    }

    // Detaches the children from the cursor on, from the last one: a detach
    // moves the groups after the subtree it takes, and past the last child
    // lie only the groups after the parent. The children land in `detached`
    // in their order.
    fn detach_children_at_cursor_into(
        &mut self,
        cursor: ChildCursor,
        detached: &mut Vec<DetachedSubtree>,
    ) {
        if self.direct_child_anchor_at_cursor(cursor).is_none() {
            return;
        }
        let first = detached.len();
        let end = self.direct_child_range(cursor.parent()).end();
        for index in (cursor.index()..end).rev() {
            if self.groups[index].parent_anchor != cursor.parent() {
                continue;
            }
            let subtree = self.detach_subtree_at_index_internal(index, false);
            if subtree.group_count() == 0 {
                log::error!(
                    "slot table stopped detaching children at cursor parent={:?} index={index} after empty subtree extraction",
                    cursor.parent(),
                );
                break;
            }
            detached.push(subtree);
        }
        detached[first..].reverse();
    }

    pub(in crate::slot) fn restore_subtree(
        &mut self,
        cursor: ChildCursor,
        key: GroupKey,
        mut subtree: DetachedSubtree,
        parent_node: Option<NodeId>,
    ) -> Result<AnchorId, DetachedSubtree> {
        if !self.subtree_restore_ready(cursor, key, &subtree) {
            return Err(subtree);
        }
        self.flush_stale_group_indexes();
        let insert_index = cursor.index();
        let parent_anchor = cursor.parent();
        let restored_group_count = subtree.groups.len();
        let Some(root) = subtree.groups.first() else {
            log::error!("slot table rejected empty detached subtree after restore preflight");
            return Err(subtree);
        };
        let restored_subtree_len = i64::from(root.subtree_len);
        let restored_subtree_node_count = i64::from(root.subtree_node_count);
        let root_anchor = root.anchor;

        let target_root_depth = if parent_anchor.is_valid() {
            let Some(parent_index) = self.active_group_index(parent_anchor) else {
                log::error!(
                    "slot table rejected detached subtree restore for stale parent anchor {parent_anchor:?}"
                );
                return Err(subtree);
            };
            let Some(depth) = self.groups[parent_index].checked_next_depth() else {
                log::error!(
                    "slot table rejected detached subtree restore because parent depth overflowed"
                );
                return Err(subtree);
            };
            depth
        } else {
            0
        };
        let depth_delta = i64::from(target_root_depth) - i64::from(subtree.groups[0].depth());

        subtree
            .group_side
            .set_group_key(&mut subtree.groups[0], key);
        subtree.groups[0].parent_anchor = parent_anchor;
        let depth_delta = CheckedU32Delta::from_i64(depth_delta, "group depth");
        for group in &mut subtree.groups {
            let shifted = checked_u32_delta(group.depth(), depth_delta, 0, "group depth");
            group.set_depth(shifted);
        }

        subtree.mark_nodes_active();
        subtree.set_root_nodes_parent(parent_node);
        subtree
            .group_side
            .reintern_node_sources(&mut subtree.nodes, &mut self.source_interner);
        self.group_side.merge_from(subtree.group_side);
        self.restore_payloads_for_groups(insert_index, &mut subtree.groups, subtree.payloads);
        self.restore_nodes_for_groups(insert_index, &mut subtree.groups, subtree.nodes);
        self.movables.note_groups(&subtree.groups, &self.group_side);
        self.groups
            .splice(insert_index..insert_index, subtree.groups);
        self.refresh_group_indexes_from(insert_index);
        self.adjust_ancestor_group_spans(
            parent_anchor,
            restored_subtree_len,
            restored_subtree_node_count,
        );
        let restored_group_range = SubtreeRange::from_root_len(insert_index, restored_group_count);
        self.refresh_payload_locations_for_group_range(restored_group_range.as_group_range());
        #[cfg(any(test, debug_assertions))]
        self.debug_assert_valid_after("restore_subtree");
        Ok(root_anchor)
    }

    pub(in crate::slot) fn root_finish_result(
        &mut self,
        state: &mut SlotWriteSessionState,
    ) -> Vec<DetachedSubtree> {
        let mut detached = Vec::new();
        if !state.root.detach_remaining_children {
            return detached;
        }

        let next_child_index = state.root.next_child_index;
        let cursor = ChildCursor::new(AnchorId::INVALID, next_child_index);
        detached.extend(self.detach_subtrees_at_cursor(cursor));
        detached
    }
}

pub(crate) fn dispose_detached_node_now(
    applier: &mut dyn Applier,
    node_id: NodeId,
) -> Result<(), NodeError> {
    let parent_id = applier.get_mut(node_id).ok().and_then(|node| node.parent());
    if let Some(parent_id) = parent_id {
        return remove_child_and_cleanup_now(applier, parent_id, node_id);
    }
    // A node without a parent left it in the child sync that removed it,
    // which told it so.
    if let Ok(node) = applier.get_mut(node_id) {
        node.unmount();
    }
    match applier.remove(node_id) {
        Ok(()) | Err(NodeError::Missing { .. }) => Ok(()),
        Err(err) => Err(err),
    }
}

pub(crate) fn dispose_detached_subtree_now(
    applier: &mut dyn Applier,
    subtree: &DetachedSubtree,
) -> Result<(), NodeError> {
    for root in subtree.collect_checked_root_nodes("immediate disposal") {
        dispose_detached_node_now(applier, root)?;
    }
    Ok(())
}
