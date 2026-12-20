use super::{
    GroupRecord, NodeRecord, SlotDebugAnchor, SlotDebugEntry, SlotDebugEntryKind, SlotDebugGroup,
    SlotDebugScope, SlotDebugSnapshot, SlotTable, SlotTableLocalDebugStats, SlotWriteSessionState,
};
use crate::{AnchorId, Key, RecomposeScope, ScopeId, collections::map::HashMap};

#[derive(Default)]
struct PendingGroupOverlay<'a> {
    subtree_len_delta: u32,
    subtree_node_delta: u32,
    late_nodes: &'a [NodeRecord],
}

#[derive(Default)]
struct PendingIntrospection<'a> {
    groups: HashMap<AnchorId, PendingGroupOverlay<'a>>,
    total_late_nodes: usize,
}

impl<'a> PendingIntrospection<'a> {
    #[cold]
    #[inline(never)]
    fn from_state(table: &SlotTable, state: Option<&'a SlotWriteSessionState>) -> Self {
        let Some(state) = state else {
            return Self::default();
        };
        if !state.has_pending_ancestor_spans && state.late_nodes.is_empty() {
            return Self::default();
        }
        let mut overlay = Self::default();
        for (anchor, groups_delta, nodes_delta) in state.pending_ancestor_span_deltas(table) {
            let entry = overlay.groups.entry(anchor).or_default();
            entry.subtree_len_delta = entry.subtree_len_delta.saturating_add(groups_delta);
            entry.subtree_node_delta = entry.subtree_node_delta.saturating_add(nodes_delta);
        }
        for (anchor, late_nodes) in state.pending_late_nodes_by_anchor(table) {
            overlay.total_late_nodes = overlay.total_late_nodes.saturating_add(late_nodes.len());
            overlay.groups.entry(anchor).or_default().late_nodes = late_nodes;
            let count = u32::try_from(late_nodes.len()).unwrap_or(u32::MAX);
            let mut current = anchor;
            while current.is_valid() {
                let entry = overlay.groups.entry(current).or_default();
                entry.subtree_node_delta = entry.subtree_node_delta.saturating_add(count);
                let Some(group_index) = table.active_group_index(current) else {
                    break;
                };
                current = table.groups[group_index].parent_anchor;
            }
        }
        overlay
    }

    fn subtree_len_delta(&self, anchor: AnchorId) -> u32 {
        self.groups
            .get(&anchor)
            .map_or(0, |entry| entry.subtree_len_delta)
    }

    fn subtree_node_delta(&self, anchor: AnchorId) -> u32 {
        self.groups
            .get(&anchor)
            .map_or(0, |entry| entry.subtree_node_delta)
    }

    fn late_nodes(&self, anchor: AnchorId) -> &'a [NodeRecord] {
        self.groups
            .get(&anchor)
            .map_or(&[], |entry| entry.late_nodes)
    }
}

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
        self.debug_stats_with_pending(None)
    }

    pub(crate) fn debug_stats_with_pending(
        &self,
        pending: Option<&SlotWriteSessionState>,
    ) -> SlotTableLocalDebugStats {
        let overlay = PendingIntrospection::from_state(self, pending);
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
            node_count: self.total_node_count()
                + self.parked_node_count()
                + overlay.total_late_nodes,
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
        self.debug_dump_groups_with_pending(None)
    }

    pub(crate) fn debug_dump_groups_with_pending(
        &self,
        pending: Option<&SlotWriteSessionState>,
    ) -> Vec<(usize, Key, Option<ScopeId>, usize)> {
        let overlay = PendingIntrospection::from_state(self, pending);
        self.logical_groups()
            .enumerate()
            .map(|(index, group)| {
                let subtree_len = group
                    .subtree_len
                    .saturating_add(overlay.subtree_len_delta(group.anchor));
                (
                    index,
                    group.static_key,
                    group.scope.as_ref().map(RecomposeScope::id),
                    subtree_len as usize,
                )
            })
            .collect()
    }

    /// Returns a copy of the groups, anchors and scopes of this table.
    /// The retained subtree counts are zero here; the composer fills them in.
    pub fn debug_snapshot(&self) -> SlotDebugSnapshot {
        self.debug_snapshot_with_pending(None)
    }

    pub(crate) fn debug_snapshot_with_pending(
        &self,
        pending: Option<&SlotWriteSessionState>,
    ) -> SlotDebugSnapshot {
        let overlay = PendingIntrospection::from_state(self, pending);
        let active_groups = self
            .logical_groups()
            .enumerate()
            .map(|(index, group)| {
                let late_len = overlay.late_nodes(group.anchor).len();
                SlotDebugGroup {
                    index,
                    anchor: group.anchor,
                    parent_anchor: group.parent_anchor,
                    static_key: group.static_key,
                    explicit_key: self.explicit_keys.explicit_key(group),
                    ordinal: group.ordinal,
                    scope_id: group.scope.as_ref().map(RecomposeScope::id),
                    depth: group.depth(),
                    subtree_len: group
                        .subtree_len
                        .saturating_add(overlay.subtree_len_delta(group.anchor)),
                    payload_len: group.payload_len as usize,
                    node_len: self.group_side.node_len(group) as usize + late_len,
                    subtree_node_count: group
                        .subtree_node_count
                        .saturating_add(overlay.subtree_node_delta(group.anchor)),
                }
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
            active_node_count: self.total_node_count()
                + self.parked_node_count()
                + overlay.total_late_nodes,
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
        self.debug_dump_slot_entries_with_pending(None)
    }

    pub(crate) fn debug_dump_slot_entries_with_pending(
        &self,
        pending: Option<&SlotWriteSessionState>,
    ) -> Vec<SlotDebugEntry> {
        let overlay = PendingIntrospection::from_state(self, pending);
        let mut rows = Vec::new();
        let prefix_len = self.groups.len();
        for (index, group) in self.logical_groups().enumerate() {
            let subtree_len = group
                .subtree_len
                .saturating_add(overlay.subtree_len_delta(group.anchor));
            let node_len =
                self.group_side.node_len(group) as usize + overlay.late_nodes(group.anchor).len();
            rows.push(SlotDebugEntry {
                kind: SlotDebugEntryKind::Group,
                path: format!("group[{index}]"),
                line: format!(
                    "Group(key={:?}, scope={:?}, subtree_len={}, payload_len={}, node_len={})",
                    self.explicit_keys.group_key(group),
                    group.scope.as_ref().map(RecomposeScope::id),
                    subtree_len,
                    group.payload_len,
                    node_len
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
            let existing = self.group_node_records_at(group_index);
            for (node_index, node) in existing.iter().enumerate() {
                push_node_entry(&mut rows, group_index, node_index, group.anchor, node);
            }
            for (offset, node) in overlay.late_nodes(group.anchor).iter().enumerate() {
                push_node_entry(
                    &mut rows,
                    group_index,
                    existing.len() + offset,
                    group.anchor,
                    node,
                );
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
    owner: AnchorId,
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
    owner: AnchorId,
    node: &NodeRecord,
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
