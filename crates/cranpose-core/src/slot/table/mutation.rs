use super::{
    super::{
        ActiveSubtreeRoot, CheckedU32Delta, ChildCursor, GroupKey, GroupRecord, checked_u32_delta,
        checked_usize_to_u32,
    },
    SlotTable,
};
use crate::AnchorId;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::slot) enum AncestorSpans {
    UpdateNow,
    DeferToFrame,
}

impl SlotTable {
    fn allocate_group_anchor(&mut self) -> Option<AnchorId> {
        self.anchors.try_allocate()
    }

    pub(super) fn allocate_group_generation(&mut self) -> u32 {
        let generation = self.next_group_generation;
        self.next_group_generation = match self.next_group_generation.checked_add(1) {
            Some(next_generation) => next_generation,
            None => {
                log::error!(
                    "slot table wrapped the group generation counter after reaching u32::MAX"
                );
                1
            }
        };
        generation
    }

    pub(in crate::slot) fn record_segment_range_update_from(&mut self, start: usize) {
        let group_span = self.groups.len().saturating_sub(start);
        self.diagnostics.record_segment_range_update(group_span);
    }

    pub(in crate::slot) fn record_segment_range_update_span(&mut self, group_span: usize) {
        self.diagnostics.record_segment_range_update(group_span);
    }

    pub(in crate::slot) fn adjust_ancestor_group_spans(
        &mut self,
        parent_anchor: AnchorId,
        subtree_delta: i64,
        node_delta: i64,
    ) {
        if (subtree_delta == 0 && node_delta == 0) || !parent_anchor.is_valid() {
            return;
        }
        let subtree_checked = (subtree_delta != 0)
            .then(|| CheckedU32Delta::from_i64(subtree_delta, "active group subtree span"));
        let node_checked = (node_delta != 0)
            .then(|| CheckedU32Delta::from_i64(node_delta, "active group subtree node count"));
        let mut current = parent_anchor;
        while current.is_valid() {
            let Some(group_index) = self.active_group_index(current) else {
                log::error!(
                    "slot table stopped ancestor span adjustment at stale parent anchor {current:?}"
                );
                return;
            };
            let group = &mut self.groups[group_index];
            if let Some(delta) = subtree_checked {
                group.subtree_len =
                    checked_u32_delta(group.subtree_len, delta, 1, "active group subtree span");
            }
            if let Some(delta) = node_checked {
                group.subtree_node_count = checked_u32_delta(
                    group.subtree_node_count,
                    delta,
                    0,
                    "active group subtree node count",
                );
            }
            current = group.parent_anchor;
        }
    }

    pub(in crate::slot) fn insert_new_group(
        &mut self,
        cursor: ChildCursor,
        key: GroupKey,
    ) -> AnchorId {
        self.insert_new_group_inner(cursor, key, AncestorSpans::UpdateNow)
            .0
    }

    // Inserts a new group, updating strict-ancestor `subtree_len` immediately
    // or deferring it to the caller's open frame per `ancestor_spans`. Returns
    // the new anchor and whether the parent frame owes `+1` to its own ancestors.
    pub(in crate::slot) fn insert_new_group_inner(
        &mut self,
        cursor: ChildCursor,
        key: GroupKey,
        ancestor_spans: AncestorSpans,
    ) -> (AnchorId, bool) {
        if !self.child_cursor_boundary_is_valid(cursor) {
            log::error!(
                "slot table rejected group insertion for invalid child cursor parent={:?} index={}",
                cursor.parent(),
                cursor.index()
            );
            return (AnchorId::INVALID, false);
        }
        let insert_index = cursor.index();
        let parent_anchor = cursor.parent();
        let (parent_index, depth) = if parent_anchor.is_valid() {
            let Some(parent_index) = self.active_group_index(parent_anchor) else {
                log::error!(
                    "slot table rejected group insertion for stale parent anchor {parent_anchor:?}"
                );
                return (AnchorId::INVALID, false);
            };
            let Some(depth) = self.groups[parent_index].checked_next_depth() else {
                log::error!(
                    "slot table rejected group insertion because parent depth overflowed for {parent_anchor:?}"
                );
                return (AnchorId::INVALID, false);
            };
            (Some(parent_index), depth)
        } else {
            (None, 0)
        };
        let Some(anchor) = self.allocate_group_anchor() else {
            log::error!(
                "slot table rejected group insertion because group anchor ids are exhausted"
            );
            return (AnchorId::INVALID, false);
        };
        let generation = self.allocate_group_generation();
        self.note_run_insert();
        let payload_start = if insert_index < self.groups.len() {
            self.groups[insert_index].payload_start
        } else {
            checked_usize_to_u32(self.payloads.len(), "group payload start")
        };
        let node_start = if insert_index < self.groups.len() {
            self.groups[insert_index].node_start
        } else {
            checked_usize_to_u32(self.nodes.len(), "group node start")
        };
        let mut record = GroupRecord {
            static_key: key.static_key,
            parent_anchor,
            anchor,
            scope: None,
            ordinal: key.ordinal,
            subtree_len: 1,
            payload_start,
            payload_len: 0,
            node_start,
            subtree_node_count: 0,
            generation,
            depth_and_flags: GroupRecord::pack_depth(depth),
            node_len_inline: 0,
        };
        if key.explicit_key().is_some() {
            self.explicit_keys.set_group_key(&mut record, key);
        }
        self.groups.insert(insert_index, record);
        self.anchors.move_active(anchor, insert_index);
        self.note_group_insert(insert_index);
        self.movables.note_group(key, anchor);
        if ancestor_spans == AncestorSpans::DeferToFrame
            && let Some(parent_idx) = parent_index
        {
            let group = &mut self.groups[parent_idx];
            group.subtree_len = checked_u32_delta(
                group.subtree_len,
                CheckedU32Delta::from_i64(1, "active group subtree span"),
                1,
                "active group subtree span",
            );
            (anchor, true)
        } else {
            self.adjust_ancestor_group_spans(parent_anchor, 1, 0);
            (anchor, false)
        }
    }

    pub(in crate::slot) fn move_later_sibling_subtree_to_cursor(
        &mut self,
        root: ActiveSubtreeRoot,
        cursor: ChildCursor,
    ) {
        if !self.child_cursor_boundary_is_valid(cursor) {
            log::error!(
                "slot table ignored keyed sibling move for invalid child cursor parent={:?} index={}",
                cursor.parent(),
                cursor.index()
            );
            return;
        }
        self.flush_stale_group_indexes();
        let anchor = root.anchor();
        let Some(from_index) = self.active_group_index(anchor) else {
            log::error!("slot table ignored keyed sibling move for stale root anchor {anchor:?}");
            return;
        };
        let Some(moving_groups) = self.group_subtree_range_at_index(from_index) else {
            log::error!(
                "slot table ignored keyed sibling move for corrupt root subtree at group index {from_index}"
            );
            return;
        };
        let insert_index = cursor.index();
        if from_index == insert_index {
            return;
        }

        let Some(moving_root) = self.group_sibling_record_at_index_checked(from_index) else {
            log::error!(
                "slot table ignored keyed sibling move for missing root group index {from_index}"
            );
            return;
        };
        if moving_root.parent_anchor != cursor.parent() {
            log::error!(
                "slot table ignored keyed sibling move for root anchor {anchor:?} outside cursor parent {:?}",
                cursor.parent()
            );
            return;
        }
        if insert_index >= from_index {
            log::error!(
                "slot table ignored keyed sibling move from index {from_index} to non-earlier cursor {insert_index}"
            );
            return;
        }

        let moved_group_count = moving_groups.len();
        let affected_group_end = moving_groups.as_group_range().end();
        let moved_payload_count =
            self.move_payloads_to_earlier_group(insert_index, from_index, moved_group_count);
        let moved_node_count =
            self.move_nodes_to_earlier_group(insert_index, from_index, moved_group_count);
        self.groups[insert_index..affected_group_end].rotate_right(moved_group_count);
        self.diagnostics.record_subtree_move(
            moved_group_count,
            moved_payload_count,
            moved_node_count,
        );
        self.refresh_group_indexes_in_range(insert_index, affected_group_end);
        #[cfg(any(test, debug_assertions))]
        self.debug_assert_valid_after("move_later_sibling_subtree_to_cursor");
    }
}
