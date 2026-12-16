use super::{
    super::{SlotTable, SlotWriteSessionState},
    SlotInvariantError,
};
use crate::AnchorId;

fn writer_frame_out_of_bounds(
    frame_index: usize,
    group_anchor: AnchorId,
    field: &'static str,
    value: usize,
    min: usize,
    max: usize,
) -> SlotInvariantError {
    SlotInvariantError::WriterFrameOutOfBounds {
        frame_index,
        group_anchor,
        field,
        value,
        min,
        max,
    }
}

fn validate_cursor(
    frame_index: usize,
    group_anchor: AnchorId,
    field: &'static str,
    value: usize,
    min: usize,
    max: usize,
) -> Result<(), SlotInvariantError> {
    if value < min || value > max {
        return Err(writer_frame_out_of_bounds(
            frame_index,
            group_anchor,
            field,
            value,
            min,
            max,
        ));
    }
    Ok(())
}

fn validate_child_boundary(
    groups: &[super::super::GroupRecord],
    frame_index: usize,
    group_anchor: AnchorId,
    expected_parent: AnchorId,
    next_child_index: usize,
    subtree_end: usize,
) -> Result<(), SlotInvariantError> {
    if next_child_index == subtree_end
        || (next_child_index < subtree_end
            && groups
                .get(next_child_index)
                .is_some_and(|group| group.parent_anchor == expected_parent))
    {
        return Ok(());
    }

    let actual_parent = groups
        .get(next_child_index)
        .map_or(AnchorId::INVALID, |group| group.parent_anchor);
    Err(SlotInvariantError::WriterFrameNotAtChildBoundary {
        frame_index,
        group_anchor,
        next_child_index,
        expected_parent,
        actual_parent,
    })
}

#[derive(Clone, Copy)]
struct ParentFrameBounds {
    group_index: Option<usize>,
    subtree_end: usize,
    depth: Option<usize>,
}

fn validate_open_frame(
    table: &SlotTable,
    effective_groups: &[super::super::GroupRecord],
    frame_index: usize,
    frame: &super::super::writer::frames::GroupFrame,
    parent: ParentFrameBounds,
) -> Result<ParentFrameBounds, SlotInvariantError> {
    let Some(group_index) = table.active_group_index(frame.group_anchor) else {
        return Err(SlotInvariantError::AnchorMismatch {
            anchor: frame.group_anchor,
            expected: parent.group_index.unwrap_or(0),
            actual: table.group_anchor_state(frame.group_anchor),
        });
    };
    let min_group_index = parent.group_index.map_or(0, |index| index + 1);
    let max_group_index = parent.subtree_end.saturating_sub(1);
    validate_cursor(
        frame_index,
        frame.group_anchor,
        "group_index",
        group_index,
        min_group_index,
        max_group_index,
    )?;

    let payload_limit = frame
        .old_payload_len
        .max(table.group_payload_len_at(group_index));
    let node_limit = frame.old_node_len.max(table.group_node_len_at(group_index));
    if let Some(parent_depth) = parent.depth {
        let expected_depth = parent_depth + 1;
        validate_cursor(
            frame_index,
            frame.group_anchor,
            "group_depth",
            table.group_depth_at_index(group_index),
            expected_depth,
            expected_depth,
        )?;
    }

    let subtree_end =
        group_index.saturating_add(effective_groups[group_index].subtree_len as usize);
    validate_cursor(
        frame_index,
        frame.group_anchor,
        "next_child_index",
        frame.next_child_index,
        group_index + 1,
        subtree_end,
    )?;
    validate_child_boundary(
        effective_groups,
        frame_index,
        frame.group_anchor,
        frame.group_anchor,
        frame.next_child_index,
        subtree_end,
    )?;
    validate_cursor(
        frame_index,
        frame.group_anchor,
        "payload_cursor",
        frame.payload_cursor,
        0,
        payload_limit,
    )?;
    validate_cursor(
        frame_index,
        frame.group_anchor,
        "node_cursor",
        frame.node_cursor,
        0,
        node_limit,
    )?;

    Ok(ParentFrameBounds {
        group_index: Some(group_index),
        subtree_end,
        depth: Some(table.group_depth_at_index(group_index)),
    })
}

impl SlotWriteSessionState {
    fn effective_groups_for_validation(
        &self,
        table: &SlotTable,
    ) -> Option<Vec<super::super::GroupRecord>> {
        if !self.has_pending_ancestor_spans {
            return None;
        }
        let mut groups: Vec<super::super::GroupRecord> = table
            .groups
            .iter()
            .map(|group| super::super::GroupRecord {
                key: group.key,
                parent_anchor: group.parent_anchor,
                depth: group.depth,
                subtree_len: group.subtree_len,
                payload_start: group.payload_start,
                payload_len: group.payload_len,
                node_start: group.node_start,
                node_len: group.node_len,
                subtree_node_count: group.subtree_node_count,
                generation: group.generation,
                anchor: group.anchor,
                scope: group.scope.clone(),
            })
            .collect();
        let mut carry_groups: u32 = 0;
        let mut carry_nodes: u32 = 0;
        for depth in (0..self.group_stack.len()).rev() {
            let frame = &self.group_stack[depth];
            if (carry_groups | carry_nodes) != 0
                && let Some(group_index) = table.active_group_index(frame.group_anchor)
            {
                let group = &mut groups[group_index];
                group.subtree_len = group.subtree_len.saturating_add(carry_groups);
                group.subtree_node_count = group.subtree_node_count.saturating_add(carry_nodes);
            }
            carry_groups = carry_groups.saturating_add(frame.pending_ancestor_groups);
            carry_nodes = carry_nodes.saturating_add(frame.pending_ancestor_nodes);
        }
        if (carry_groups | carry_nodes) != 0
            && !self.group_stack.is_empty()
            && let Some(root_index) = table.active_group_index(self.group_stack[0].group_anchor)
        {
            let mut current = groups[root_index].parent_anchor;
            while current.is_valid() {
                let Some(group_index) = table.active_group_index(current) else {
                    break;
                };
                let group = &mut groups[group_index];
                group.subtree_len = group.subtree_len.saturating_add(carry_groups);
                group.subtree_node_count = group.subtree_node_count.saturating_add(carry_nodes);
                current = group.parent_anchor;
            }
        }
        Some(groups)
    }

    pub(crate) fn validate(&self, table: &SlotTable) -> Result<(), SlotInvariantError> {
        if self.has_pending_payload_location_refreshes() {
            return Err(SlotInvariantError::WriterPendingPayloadLocationRefreshes {
                count: self.pending_payload_location_refresh_count(),
            });
        }
        let effective_owned = self.effective_groups_for_validation(table);
        let effective_groups = effective_owned.as_deref().unwrap_or(&table.groups);
        if crate::slot::slot_validation_diagnostics_enabled() {
            table.validate_with_groups(effective_groups)?;
        } else {
            table.assert_fast_integrity("slot writer validation");
        }

        validate_cursor(
            0,
            AnchorId::INVALID,
            "root.next_child_index",
            self.root.next_child_index,
            0,
            effective_groups.len(),
        )?;
        if self.root.detach_remaining_children {
            validate_child_boundary(
                effective_groups,
                0,
                AnchorId::INVALID,
                AnchorId::INVALID,
                self.root.next_child_index,
                effective_groups.len(),
            )?;
        }

        let mut parent = ParentFrameBounds {
            group_index: None,
            subtree_end: effective_groups.len(),
            depth: None,
        };
        for (depth, frame) in self.group_stack.iter().enumerate() {
            parent = validate_open_frame(table, effective_groups, depth + 1, frame, parent)?;
        }

        Ok(())
    }

    pub(in crate::slot) fn debug_assert_valid_after(
        &self,
        table: &SlotTable,
        operation: &'static str,
    ) {
        if let Err(err) = self.validate(table) {
            panic!("slot writer invariant violation after {operation}: {err:?}");
        }
    }
}
