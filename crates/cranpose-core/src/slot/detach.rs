use super::{
    CheckedU32Delta, ChildCursor, DetachedSubtree, GroupKey, GroupSideData, SlotTable,
    SlotWriteSessionState, SubtreeRange, checked_u32_delta, checked_usize_to_i64,
};
use crate::{AnchorId, Applier, NodeError, NodeId, detach_child_from_parent};

impl SlotTable {
    fn flush_group_index_refresh_from(&mut self, start: Option<usize>) {
        if let Some(start) = start {
            self.refresh_group_indexes_from(start);
        }
    }

    fn detach_range(&mut self, range: SubtreeRange) -> Vec<super::DetachedGroup> {
        let explicit_keys = &mut self.explicit_keys;
        let mut out = Vec::with_capacity(range.len());
        for record in self.groups.drain(range.as_range()) {
            let explicit = if record.has_explicit_key() {
                explicit_keys.remove(record.anchor)
            } else {
                None
            };
            out.push(super::DetachedGroup::new(record, explicit));
        }
        out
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
        let root_key = root.group_key();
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

    #[inline(never)]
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
                source_origin: super::types::DetachedNodeSources::None,
                payloads: Vec::new(),
                nodes: Vec::new(),
            };
        };
        let root_subtree_node_count = self.groups[root_index].subtree_node_count;
        let mut removed_groups = self.detach_range(removed_group_range);
        if removed_groups.is_empty() {
            log::error!("slot table detached an empty subtree for group index {root_index}");
            return DetachedSubtree {
                groups: removed_groups,
                group_side: GroupSideData::default(),
                source_origin: super::types::DetachedNodeSources::None,
                payloads: Vec::new(),
                nodes: Vec::new(),
            };
        }
        let removed_payloads = self.detach_payloads_for_groups(root_index, &mut removed_groups);
        let removed_nodes = self.detach_nodes_for_groups(root_index, &mut removed_groups);
        let subtree = self.finish_detached_subtree(
            root_parent_anchor,
            removed_groups,
            removed_payloads,
            removed_nodes,
            root_subtree_node_count,
            refresh_indexes.then_some(root_index),
        );
        #[cfg(any(test, debug_assertions))]
        if refresh_indexes {
            self.debug_assert_valid_after("detach_subtree");
        }
        subtree
    }

    #[inline]
    pub(in crate::slot) fn finish_detached_subtree(
        &mut self,
        root_parent_anchor: AnchorId,
        mut removed_groups: Vec<super::DetachedGroup>,
        removed_payloads: Vec<super::PayloadRecord>,
        removed_nodes: Vec<super::NodeRecord>,
        root_subtree_node_count: u32,
        refresh_from: Option<usize>,
    ) -> DetachedSubtree {
        let root_subtree_len = removed_groups.len();
        let detached_root_depth = removed_groups[0].depth();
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
        self.clear_group_indexes(&removed_groups);
        let removed_side = self
            .group_side
            .take_rare_for_groups(&removed_groups, &removed_nodes);
        let source_origin = if removed_nodes.iter().any(|node| {
            let id = node.source_id();
            id != super::types::NODE_SOURCE_ROOT_ID && id != super::types::NODE_SOURCE_SPILL_ID
        }) {
            self.source_interner.snapshot()
        } else {
            super::types::DetachedNodeSources::None
        };
        if let Some(start) = refresh_from {
            self.refresh_group_indexes_from(start);
        }
        self.adjust_ancestor_group_spans(
            root_parent_anchor,
            -checked_usize_to_i64(root_subtree_len, "detached subtree length"),
            -i64::from(root_subtree_node_count),
        );
        let subtree = DetachedSubtree {
            groups: removed_groups,
            group_side: removed_side,
            source_origin,
            payloads: removed_payloads,
            nodes: removed_nodes,
        };
        #[cfg(any(test, debug_assertions))]
        subtree
            .validate_detached()
            .expect("detached subtree must validate after detach");
        subtree
    }

    pub(in crate::slot) fn detach_subtrees_at_cursor(
        &mut self,
        cursor: ChildCursor,
    ) -> Vec<DetachedSubtree> {
        if self.insert_run_is_parked() {
            if cursor.index() == self.groups.len() {
                return self.detach_parked_children(cursor.parent());
            }
            self.settle_insert_run();
        }
        let mut detached = Vec::new();
        if self.direct_child_anchor_at_cursor(cursor).is_none() {
            return detached;
        }
        self.detach_children_at_cursor_into(cursor, &mut detached);
        self.flush_group_index_refresh_from(Some(cursor.index()));
        #[cfg(any(test, debug_assertions))]
        if !detached.is_empty() {
            self.debug_assert_valid_after("detach_subtrees_at_cursor");
        }
        if cursor.index() < self.groups.len() && !detached.is_empty() {
            self.note_detach_before_tail(cursor.index());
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

    #[cold]
    #[inline(never)]
    fn reintern_origin_sources(
        &mut self,
        origin: &super::types::DetachedNodeSources,
        subtree: &mut DetachedSubtree,
    ) {
        for node in &mut subtree.nodes {
            let id = node.source_id();
            if id != super::types::NODE_SOURCE_ROOT_ID && id != super::types::NODE_SOURCE_SPILL_ID {
                let source = origin.resolve(id);
                let next_id = self.source_interner.intern(source);
                node.set_source_id(next_id);
                if next_id == super::types::NODE_SOURCE_SPILL_ID {
                    subtree.group_side.insert_spilled_node_source(node, source);
                }
            }
        }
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

        subtree.groups[0].set_group_key(key);
        subtree.groups[0].parent_anchor = parent_anchor;
        let depth_delta = CheckedU32Delta::from_i64(depth_delta, "group depth");
        for group in &mut subtree.groups {
            let shifted = checked_u32_delta(group.depth(), depth_delta, 0, "group depth");
            group.set_depth(shifted);
        }

        subtree.mark_nodes_active();
        subtree.set_root_nodes_parent(parent_node);
        let origin = std::mem::take(&mut subtree.source_origin);
        if let Some(origin_id) = origin.id()
            && origin_id != self.source_interner.id()
        {
            self.reintern_origin_sources(&origin, &mut subtree);
        }
        subtree
            .group_side
            .reintern_node_sources(&mut subtree.nodes, &mut self.source_interner);
        self.group_side.merge_from(subtree.group_side);
        self.restore_payloads_for_groups(insert_index, &mut subtree.groups, subtree.payloads);
        self.restore_nodes_for_groups(insert_index, &mut subtree.groups, subtree.nodes);
        self.movables.note_detached_groups(&subtree.groups);
        for group in &subtree.groups {
            if let Some(explicit) = group.explicit_key() {
                self.explicit_keys.insert(group.anchor, explicit);
            }
        }
        self.groups.splice(
            insert_index..insert_index,
            subtree.groups.into_iter().map(|group| group.record),
        );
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
        if !state.root.detach_remaining_children {
            return Vec::new();
        }

        let cursor = ChildCursor::new(AnchorId::INVALID, state.root.next_child_index);
        self.detach_subtrees_at_cursor(cursor)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NodeDisposalStage {
    UnmountAndRemove,
    RemoveOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PendingNodeDisposal {
    pub(crate) id: NodeId,
    pub(crate) generation: u32,
    pub(crate) stage: NodeDisposalStage,
}

impl PendingNodeDisposal {
    pub(crate) const fn new(id: NodeId, generation: u32) -> Self {
        Self {
            id,
            generation,
            stage: NodeDisposalStage::UnmountAndRemove,
        }
    }
}

pub(crate) struct PendingSubtreeDisposal {
    subtree: DetachedSubtree,
    // Remaining roots in reverse order so `pop()` visits them in emission order.
    // `None` on the first attempt avoids a heap allocation on the happy path.
    remaining_roots: Option<Vec<PendingNodeDisposal>>,
}

impl PendingSubtreeDisposal {
    pub(crate) fn new(subtree: DetachedSubtree) -> Self {
        Self {
            subtree,
            remaining_roots: None,
        }
    }

    pub(crate) fn dispose_now(&mut self, applier: &mut dyn Applier) -> Result<(), NodeError> {
        if let Some(remaining) = self.remaining_roots.as_mut() {
            return dispose_remaining_roots(remaining, applier);
        }
        dispose_fresh_subtree_roots(&self.subtree, applier, &mut self.remaining_roots)
    }

    pub(crate) fn append_pending_roots(&self, out: &mut Vec<PendingNodeDisposal>) {
        if let Some(remaining) = &self.remaining_roots {
            out.extend(remaining.iter().rev().copied());
        } else {
            self.subtree.append_disposal_roots(out);
        }
    }

    pub(crate) fn into_subtree(self) -> DetachedSubtree {
        self.subtree
    }
}

pub(crate) fn dispose_pending_node_now(
    applier: &mut dyn Applier,
    pending: &mut PendingNodeDisposal,
) -> Result<(), NodeError> {
    if applier.node_generation(pending.id) != pending.generation {
        return Ok(());
    }
    if pending.stage == NodeDisposalStage::UnmountAndRemove {
        match applier.get_mut(pending.id) {
            Ok(node) => {
                if let Some(parent_id) = node.parent() {
                    detach_child_from_parent(applier, parent_id, pending.id)?;
                    if applier.node_generation(pending.id) != pending.generation {
                        return Ok(());
                    }
                    match applier.get_mut(pending.id) {
                        Ok(node) if node.parent().is_some() => return Ok(()),
                        Ok(node) => {
                            node.unmount();
                            pending.stage = NodeDisposalStage::RemoveOnly;
                        }
                        Err(NodeError::Missing { .. }) => {
                            pending.stage = NodeDisposalStage::RemoveOnly;
                        }
                        Err(err) => return Err(err),
                    }
                } else {
                    node.unmount();
                    pending.stage = NodeDisposalStage::RemoveOnly;
                }
            }
            Err(NodeError::Missing { .. }) => {
                pending.stage = NodeDisposalStage::RemoveOnly;
            }
            Err(err) => return Err(err),
        }
    }
    match applier.remove(pending.id) {
        Ok(()) | Err(NodeError::Missing { .. }) => Ok(()),
        Err(err) => Err(err),
    }
}

pub(crate) fn dispose_remaining_roots(
    remaining: &mut Vec<PendingNodeDisposal>,
    applier: &mut dyn Applier,
) -> Result<(), NodeError> {
    while let Some(mut root) = remaining.pop() {
        if let Err(err) = dispose_pending_node_now(applier, &mut root) {
            remaining.push(root);
            return Err(err);
        }
    }
    Ok(())
}

pub(crate) fn dispose_fresh_subtree_roots(
    subtree: &DetachedSubtree,
    applier: &mut dyn Applier,
    remaining_out: &mut Option<Vec<PendingNodeDisposal>>,
) -> Result<(), NodeError> {
    let mut visited = 0usize;
    let mut failed_at = None;
    let result = subtree.try_for_each_checked_disposal_root("immediate disposal", |mut root| {
        if let Err(err) = dispose_pending_node_now(applier, &mut root) {
            failed_at = Some((visited, root));
            return Err(err);
        }
        visited += 1;
        Ok(())
    });
    if let Err(err) = result {
        if let Some((failed_index, failed_root)) = failed_at {
            *remaining_out =
                Some(subtree.collect_remaining_disposal_roots_rev(failed_index, failed_root));
        }
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn dispose_detached_subtree_now(
    applier: &mut dyn Applier,
    subtree: &DetachedSubtree,
) -> Result<(), NodeError> {
    subtree.try_for_each_checked_disposal_root("immediate disposal", |mut root| {
        dispose_pending_node_now(applier, &mut root)
    })
}
