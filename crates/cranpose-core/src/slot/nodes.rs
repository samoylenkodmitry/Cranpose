use super::{
    DetachedGroup, FoundNodeRecord, GroupRecord, NodeRecord, NodeSlotUpdate, SlotTable,
    checked_usize_to_i64, checked_usize_to_u32, table::mutation::AncestorSpans,
};
use crate::AnchorId;
#[cfg(test)]
use crate::NodeId;

#[derive(Clone, Copy)]
pub(super) struct NodeRecordWrite {
    pub(super) record: NodeRecord,
    pub(super) source: crate::Key,
    pub(super) child_groups_before: u32,
}

impl SlotTable {
    pub(in crate::slot) fn group_node_len_at(&self, group_index: usize) -> usize {
        self.group_side.node_len(&self.groups[group_index]) as usize
    }

    // The records of the group's own nodes.
    pub(in crate::slot) fn own_node_records(&self, group: &GroupRecord) -> &[NodeRecord] {
        self.nodes
            .run(group.node_start, self.group_side.node_len(group))
            .unwrap_or_else(|| {
                log::error!(
                    "slot table ignored the node records of group {:?} outside their list",
                    group.anchor
                );
                &[]
            })
    }

    pub(in crate::slot) fn group_node_records_at(&self, group_index: usize) -> &[NodeRecord] {
        self.own_node_records(&self.groups[group_index])
    }

    #[cfg(test)]
    pub(in crate::slot) fn group_node_record_at(
        &self,
        group_index: usize,
        node_index: usize,
    ) -> &NodeRecord {
        self.group_node_records_at(group_index)
            .get(node_index)
            .expect("node index should resolve")
    }

    #[cfg(test)]
    pub(in crate::slot) fn group_node_record_at_mut(
        &mut self,
        group_index: usize,
        node_index: usize,
    ) -> &mut NodeRecord {
        let group = &self.groups[group_index];
        self.nodes
            .run_mut(group.node_start, self.group_side.node_len(group))
            .and_then(|records| records.get_mut(node_index))
            .expect("node index should resolve")
    }

    pub(in crate::slot) fn total_node_count(&self) -> usize {
        self.nodes.len()
    }

    pub(super) fn node_heap_bytes(&self) -> usize {
        self.nodes.heap_bytes() + self.group_side.node_side_heap_bytes()
    }

    pub(super) fn node_debug_capacity(&self) -> usize {
        self.nodes.capacity()
    }

    #[cfg(test)]
    pub(super) fn record_node_at_cursor(
        &mut self,
        owner: AnchorId,
        node_index: usize,
        id: NodeId,
        parent_id: Option<NodeId>,
        generation: u32,
        source: crate::Key,
    ) -> NodeSlotUpdate {
        let Some(group_index) = self.active_group_index(owner) else {
            log::error!(
                "slot table ignored node record for stale owner anchor {owner:?}; node id={id}"
            );
            return NodeSlotUpdate::Inserted { id, generation };
        };
        self.record_node_at(
            group_index,
            node_index,
            NodeRecordWrite {
                record: NodeRecord::active(id, parent_id, generation, 0),
                source,
                child_groups_before: 0,
            },
            AncestorSpans::UpdateNow,
        )
        .0
    }

    // Records `write` at `node_index` of the group at `group_index`: over the
    // record of the same node there, or as a new record. Returns `true` when
    // `ancestor_spans` left a `+1` node span to the open frame.
    pub(super) fn record_node_at(
        &mut self,
        group_index: usize,
        node_index: usize,
        write: NodeRecordWrite,
        ancestor_spans: AncestorSpans,
    ) -> (NodeSlotUpdate, bool) {
        let NodeRecordWrite {
            mut record,
            source,
            child_groups_before,
        } = write;
        let source = (source, self.source_interner.intern(source));
        let (id, generation) = (record.id(), record.generation);
        let group = &mut self.groups[group_index];
        let node_len = self.group_side.node_len(group);
        if node_index < node_len as usize
            && let Some(existing) = self
                .nodes
                .run_mut(group.node_start, node_len)
                .and_then(|records| records.get_mut(node_index))
                .filter(|existing| existing.id() == id)
        {
            self.group_side.remove_node_side(existing);
            self.group_side
                .set_node_side(&mut record, source, child_groups_before);
            let old_generation = std::mem::replace(existing, record).generation;
            let update = if old_generation == generation {
                NodeSlotUpdate::Reused { id, generation }
            } else {
                NodeSlotUpdate::Replaced {
                    old_id: id,
                    old_generation,
                    new_id: id,
                    new_generation: generation,
                }
            };
            return (update, false);
        }
        self.group_side
            .set_node_side(&mut record, source, child_groups_before);
        let offset = if node_index >= node_len as usize {
            node_len
        } else {
            u32::try_from(node_index).map_or(node_len, |index| index.min(node_len))
        };
        group.node_start = self
            .nodes
            .insert(group.node_start, node_len, offset, record);
        self.group_side.set_node_len(group, node_len + 1);
        let deferred = ancestor_spans == AncestorSpans::DeferToFrame;
        if deferred {
            if let Some(next) = group.subtree_node_count.checked_add(1) {
                group.subtree_node_count = next;
            } else {
                self.add_group_span_deltas(group_index, 0, 1);
            }
        } else {
            let owner = group.anchor;
            self.adjust_ancestor_group_spans(owner, 0, 1);
        }
        (NodeSlotUpdate::Inserted { id, generation }, deferred)
    }

    pub(super) fn peek_node_for_emit_at(
        &self,
        group_index: usize,
        node_cursor: usize,
        mixed_source: crate::Key,
        child_groups_before: u32,
        skip_matches: usize,
    ) -> Option<FoundNodeRecord> {
        let records = self.group_node_records_at(group_index);
        let at_cursor = records.get(node_cursor)?;
        let Some(target_id) = self.source_interner.lookup(mixed_source) else {
            return self.peek_spilled_node_for_emit_at(
                records,
                node_cursor,
                at_cursor,
                mixed_source,
                child_groups_before,
                skip_matches,
            );
        };
        if skip_matches == 0 && at_cursor.source_id() == target_id {
            return Some(peek_record_at_cursor(
                node_cursor,
                at_cursor,
                child_groups_before,
            ));
        }
        find_matching_record(records, node_cursor, skip_matches, |record| {
            record.source_id() == target_id
        })
    }

    #[cold]
    #[inline(never)]
    fn peek_spilled_node_for_emit_at(
        &self,
        records: &[NodeRecord],
        node_cursor: usize,
        at_cursor: &NodeRecord,
        mixed_source: crate::Key,
        child_groups_before: u32,
        skip_matches: usize,
    ) -> Option<FoundNodeRecord> {
        if !self.source_interner.is_full() {
            return None;
        }
        if skip_matches == 0
            && self
                .group_side
                .node_source(at_cursor, &self.source_interner)
                == mixed_source
        {
            return Some(peek_record_at_cursor(
                node_cursor,
                at_cursor,
                child_groups_before,
            ));
        }
        find_matching_record(records, node_cursor, skip_matches, |record| {
            self.group_side.node_source(record, &self.source_interner) == mixed_source
        })
    }

    pub(super) fn rotate_node_record_to_cursor_at(
        &mut self,
        group_index: usize,
        found_index: usize,
        cursor_index: usize,
    ) {
        let group = &self.groups[group_index];
        if let Some(records) = self
            .nodes
            .run_mut(group.node_start, self.group_side.node_len(group))
        {
            records[cursor_index..=found_index].rotate_right(1);
        }
    }

    #[cfg(test)]
    pub(super) fn node_identity_at_cursor(
        &self,
        owner: AnchorId,
        node_index: usize,
    ) -> Option<(NodeId, u32, crate::Key)> {
        let group_index = self.active_group_index(owner)?;
        if node_index >= self.group_node_len_at(group_index) {
            return None;
        }
        let node = self.group_node_records_at(group_index).get(node_index)?;
        Some((
            node.id(),
            node.generation,
            self.group_side.node_source(node, &self.source_interner),
        ))
    }

    pub(super) fn remove_group_node_tail_at_cursor(
        &mut self,
        owner: AnchorId,
        node_cursor: usize,
    ) -> Vec<NodeRecord> {
        let Some(group_index) = self.active_group_index(owner) else {
            log::error!("slot table ignored node-tail removal for stale owner anchor {owner:?}");
            return Vec::new();
        };
        let Some(removed) = self.group_node_records_at(group_index).get(node_cursor..) else {
            return Vec::new();
        };
        let removed = removed.to_vec();
        if removed.is_empty() {
            return removed;
        }
        let group = &mut self.groups[group_index];
        let node_len = self.group_side.node_len(group);
        let kept = node_len - u32::try_from(removed.len()).unwrap_or(node_len);
        self.nodes.truncate(group.node_start, node_len, kept);
        self.group_side.set_node_len(group, kept);
        for node in &removed {
            self.group_side.remove_node_side(node);
        }
        let removed_len = checked_usize_to_i64(removed.len(), "removed node count");
        self.adjust_ancestor_group_spans(owner, 0, -removed_len);
        removed
    }

    // Takes the records of `groups`, which just left the table, in their
    // order. Each group's start names its place in the returned list.
    pub(super) fn detach_nodes_for_groups(
        &mut self,
        groups: &mut [DetachedGroup],
        node_count: usize,
    ) -> Vec<NodeRecord> {
        let mut detached = Vec::with_capacity(node_count);
        for group in groups.iter_mut().filter(|group| group.has_nodes()) {
            let node_len = self.group_side.node_len(group);
            let start = checked_usize_to_u32(detached.len(), "detached node start");
            // Most groups have one node, so a loop beats a call to copy a slice.
            for record in self.own_node_records(group) {
                detached.push(*record);
            }
            self.nodes.truncate(group.node_start, node_len, 0);
            group.node_start = start;
        }
        detached
    }

    // Puts the records of `groups`, which come back, into the list: the
    // starts name places in `nodes`.
    pub(super) fn restore_nodes_for_groups(
        &mut self,
        groups: &mut [DetachedGroup],
        nodes: Vec<NodeRecord>,
    ) {
        if nodes.is_empty() {
            return;
        }
        let start = self.nodes.push_run(nodes);
        for group in groups.iter_mut().filter(|group| group.has_nodes()) {
            group.node_start += start;
        }
    }
}

#[inline]
fn peek_record_at_cursor(
    node_cursor: usize,
    at_cursor: &NodeRecord,
    child_groups_before: u32,
) -> FoundNodeRecord {
    if at_cursor.lifecycle() == super::NodeLifecycle::Active
        && !at_cursor.has_spilled_child_groups()
        && u32::from(at_cursor.inline_child_groups_before()) == child_groups_before
    {
        FoundNodeRecord::in_place(node_cursor, at_cursor)
    } else {
        FoundNodeRecord::adopt(node_cursor, at_cursor)
    }
}

#[inline(never)]
fn find_matching_record(
    records: &[NodeRecord],
    from_index: usize,
    mut remaining: usize,
    mut matches: impl FnMut(&NodeRecord) -> bool,
) -> Option<FoundNodeRecord> {
    for (index, record) in records.iter().enumerate().skip(from_index) {
        if matches(record) {
            if remaining == 0 {
                return Some(FoundNodeRecord::adopt(index, record));
            }
            remaining -= 1;
        }
    }
    None
}
