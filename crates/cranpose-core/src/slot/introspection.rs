use super::{
    GroupRecord, SlotDebugAnchor, SlotDebugEntry, SlotDebugEntryKind, SlotDebugGroup,
    SlotDebugScope, SlotDebugSnapshot, SlotTable, SlotTableLocalDebugStats,
};
use crate::{Key, RecomposeScope, ScopeId};

impl SlotTable {
    fn group_heap_bytes(&self) -> usize {
        self.groups.capacity() * size_of::<GroupRecord>()
    }

    fn logical_groups(&self) -> impl Iterator<Item = &GroupRecord> {
        self.groups.iter().chain(self.parked_groups().iter())
    }

    /// Heap bytes reserved by the table for groups, payloads, nodes and anchors.
    pub fn heap_bytes(&self) -> usize {
        self.group_heap_bytes()
            + self.payloads.heap_bytes()
            + self.node_heap_bytes()
            + self.anchors.heap_bytes()
            + self.payload_anchors.heap_bytes()
    }

    /// Returns size and count figures for this table alone, without retained or pending-drop data.
    pub fn debug_stats(&self) -> SlotTableLocalDebugStats {
        SlotTableLocalDebugStats {
            group_count: self.groups.len() + self.parked_group_count(),
            group_capacity: self.groups.capacity(),
            group_record_size: size_of::<GroupRecord>(),
            group_heap_bytes: self.group_heap_bytes(),
            payload_count: self.total_payload_count() + self.parked_payload_count(),
            payload_capacity: self.payloads.capacity(),
            active_payload_anchor_count: self.payload_anchors.active_len(),
            payload_anchor_slot_count: self.payload_anchors.slot_len(),
            detached_payload_anchor_count: self.payload_anchors.detached_len(),
            invalidated_payload_anchor_count: self.payload_anchors.invalidated_len(),
            free_payload_anchor_count: self.payload_anchors.free_len(),
            payload_anchor_capacity: self.payload_anchors.capacity(),
            payload_anchor_heap_bytes: self.payload_anchors.heap_bytes(),
            node_count: self.total_node_count() + self.parked_node_count(),
            node_capacity: self.node_debug_capacity(),
            active_anchor_count: self.anchors.active_len(),
            anchor_slot_count: self.anchors.slot_len(),
            detached_anchor_count: self.anchors.detached_len(),
            invalidated_anchor_count: self.anchors.invalidated_len(),
            free_anchor_count: self.anchors.free_len(),
            anchor_capacity: self.anchors.capacity(),
            anchor_heap_bytes: self.anchors.heap_bytes(),
            #[cfg(any(test, feature = "leak-debug"))]
            mutation: super::SlotTableMutationDebugStats {
                payload_shift_bytes: self.payloads.shift_bytes(),
                ..self.diagnostics
            },
        }
    }

    /// Returns one `(group index, call site key, scope id, subtree length)` tuple per group.
    pub fn debug_dump_groups(&self) -> Vec<(usize, Key, Option<ScopeId>, usize)> {
        self.logical_groups()
            .enumerate()
            .map(|(index, group)| {
                (
                    index,
                    group.static_key,
                    group.scope.as_ref().map(RecomposeScope::id),
                    group.subtree_len as usize,
                )
            })
            .collect()
    }

    /// Returns a copy of the groups, anchors and scopes of this table.
    /// The retained subtree counts are zero here; the composer fills them in.
    pub fn debug_snapshot(&self) -> SlotDebugSnapshot {
        let active_groups = self
            .logical_groups()
            .enumerate()
            .map(|(index, group)| SlotDebugGroup {
                index,
                anchor: group.anchor,
                parent_anchor: group.parent_anchor,
                static_key: group.static_key,
                explicit_key: self.explicit_keys.explicit_key(group),
                ordinal: group.ordinal,
                scope_id: group.scope.as_ref().map(RecomposeScope::id),
                depth: group.depth(),
                subtree_len: group.subtree_len,
                payload_len: group.payload_len as usize,
                node_len: self.group_side.node_len(group) as usize,
                subtree_node_count: group.subtree_node_count,
            })
            .collect::<Vec<_>>();
        let mut anchors = self
            .anchors
            .active_entries()
            .map(|(anchor, stored)| SlotDebugAnchor {
                anchor,
                group_index: self
                    .resolve_group_index(stored, anchor)
                    .or_else(|| self.parked_anchor_logical_index(anchor))
                    .unwrap_or(stored),
            })
            .collect::<Vec<_>>();
        anchors.sort_by_key(|entry| entry.group_index);

        let mut scopes = self
            .logical_groups()
            .enumerate()
            .filter_map(|(group_index, group)| {
                group.scope.as_ref().map(|scope| SlotDebugScope {
                    scope_id: scope.id(),
                    anchor: group.anchor,
                    group_index,
                })
            })
            .collect::<Vec<_>>();
        scopes.sort_by_key(|entry| entry.scope_id);

        SlotDebugSnapshot {
            active_payload_count: self.total_payload_count() + self.parked_payload_count(),
            active_node_count: self.total_node_count() + self.parked_node_count(),
            active_scope_count: scopes.len(),
            active_groups,
            anchors,
            scopes,
            retained_subtree_count: 0,
            retained_group_count: 0,
            retained_payload_count: 0,
            retained_node_count: 0,
            retained_scope_count: 0,
        }
    }

    /// Returns one row per group, payload and node in the table, in that order.
    pub fn debug_dump_slot_entries(&self) -> Vec<SlotDebugEntry> {
        let mut rows = Vec::new();
        let prefix_len = self.groups.len();
        for (index, group) in self.logical_groups().enumerate() {
            rows.push(SlotDebugEntry {
                kind: SlotDebugEntryKind::Group,
                path: format!("group[{index}]"),
                line: format!(
                    "Group(key={:?}, scope={:?}, subtree_len={}, payload_len={}, node_len={})",
                    self.explicit_keys.group_key(group),
                    group.scope.as_ref().map(RecomposeScope::id),
                    group.subtree_len,
                    group.payload_len,
                    self.group_side.node_len(group)
                ),
            });
        }
        for (group_index, group) in self.groups.iter().enumerate() {
            for (payload_index, payload) in self.group_payload_records_at(group_index).enumerate() {
                push_payload_entry(&mut rows, group_index, payload_index, group.anchor, payload);
            }
        }
        for (parked_offset, group) in self.parked_groups().iter().enumerate() {
            let group_index = prefix_len + parked_offset;
            for (payload_index, &slot) in self
                .parked_group_payload_slots(parked_offset)
                .iter()
                .enumerate()
            {
                if let Some(payload) = self.payloads.record_by_slot(slot) {
                    push_payload_entry(
                        &mut rows,
                        group_index,
                        payload_index,
                        group.anchor,
                        payload,
                    );
                }
            }
        }
        for (group_index, group) in self.groups.iter().enumerate() {
            for (node_index, node) in self.group_node_records_at(group_index).iter().enumerate() {
                push_node_entry(&mut rows, group_index, node_index, group.anchor, node);
            }
        }
        for (parked_offset, group) in self.parked_groups().iter().enumerate() {
            let group_index = prefix_len + parked_offset;
            for (node_index, node) in self.parked_group_nodes(parked_offset).iter().enumerate() {
                push_node_entry(&mut rows, group_index, node_index, group.anchor, node);
            }
        }
        rows
    }
}

fn push_payload_entry(
    rows: &mut Vec<SlotDebugEntry>,
    group_index: usize,
    payload_index: usize,
    owner: crate::AnchorId,
    payload: &super::PayloadRecord,
) {
    rows.push(SlotDebugEntry {
        kind: SlotDebugEntryKind::Payload,
        path: format!("group[{group_index}].payload[{payload_index}]"),
        line: format!(
            "Payload(owner={owner:?}, kind={}, type={})",
            payload.kind().label(),
            (payload.payload_type.type_name)()
        ),
    });
}

fn push_node_entry(
    rows: &mut Vec<SlotDebugEntry>,
    group_index: usize,
    node_index: usize,
    owner: crate::AnchorId,
    node: &super::NodeRecord,
) {
    rows.push(SlotDebugEntry {
        kind: SlotDebugEntryKind::Node,
        path: format!("group[{group_index}].node[{node_index}]"),
        line: format!(
            "Node(owner={owner:?}, parent={:?}, id={}, gen={}, lifecycle={:?})",
            node.parent_id,
            node.id(),
            node.generation,
            node.lifecycle()
        ),
    });
}
