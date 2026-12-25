use std::{convert::Infallible, ops::ControlFlow};

use super::super::{
    GroupRecord, NodeRecord, NodeSlotUpdate, RootNodeIds, SlotTable, SlotWriteSession,
};
use crate::{NodeId, PackedNodeId};

impl SlotTable {
    pub(in crate::slot) fn subtree_root_node_ids_at(&self, group_index: usize) -> RootNodeIds {
        let mut roots = RootNodeIds::new();
        self.for_each_subtree_root_node_id_at(group_index, |id| roots.push(id));
        roots
    }

    /// Calls `f` with each root node of the subtree at `group_index`, the
    /// records sharing its first record's parent, in the order the
    /// composition emitted them.
    pub(in crate::slot) fn for_each_subtree_root_node_id_at(
        &self,
        group_index: usize,
        mut f: impl FnMut(NodeId),
    ) {
        let Some((holder, group)) = self.first_group_with_nodes_at(group_index) else {
            return;
        };
        let Some(first) = self.nodes.get(group.node_start as usize) else {
            return;
        };
        let parent = first.parent_id.get();
        #[cfg(any(test, debug_assertions))]
        self.debug_assert_roots_in_emission_order(group_index, parent);
        // A group with all the nodes of the subtree has all its roots.
        let holds_all = self
            .groups
            .get(group_index)
            .is_some_and(|whole| whole.subtree_node_count == group.subtree_node_count);
        let from = if holds_all { holder } else { group_index };
        let ControlFlow::Continue(()) = self.try_for_each_root_in(from, parent, &mut |id| {
            f(id);
            ControlFlow::<Infallible>::Continue(())
        });
    }

    /// The root node the subtree at `group_index` emitted first.
    pub(in crate::slot) fn first_subtree_root_node_id_at(
        &self,
        group_index: usize,
    ) -> Option<NodeId> {
        let first = self.subtree_first_record_at(group_index)?;
        // The subtree's first record is a root. The groups above its own
        // group hold no records, so it is the first one emitted unless its
        // group composed a child group before it.
        let found = if self.group_side.node_child_groups_before(first) == 0 {
            Some(first.id())
        } else {
            self.try_for_each_root_in(group_index, first.parent_id.get(), &mut ControlFlow::Break)
                .break_value()
        };
        #[cfg(any(test, debug_assertions))]
        if crate::slot::slot_validation_diagnostics_enabled() {
            assert_eq!(
                found,
                self.try_for_each_root_in(
                    group_index,
                    first.parent_id.get(),
                    &mut ControlFlow::Break
                )
                .break_value(),
                "the first root must be the first one the subtree emitted"
            );
        }
        found
    }

    // The subtree's first record, whose parent all its roots share. `None`
    // when the subtree holds no nodes.
    pub(in crate::slot) fn subtree_first_record_at(
        &self,
        group_index: usize,
    ) -> Option<&NodeRecord> {
        let (_, group) = self.first_group_with_nodes_at(group_index)?;
        self.nodes.get(group.node_start as usize)
    }

    // The first group of the subtree that has nodes of its own.
    fn first_group_with_nodes_at(&self, group_index: usize) -> Option<(usize, &GroupRecord)> {
        let mut index = group_index;
        let mut group = self.groups.get(index)?;
        if group.subtree_node_count == 0 {
            return None;
        }
        while !group.has_nodes() {
            index += if group.subtree_node_count > 0 {
                1
            } else {
                (group.subtree_len as usize).max(1)
            };
            group = self.groups.get(index)?;
        }
        Some((index, group))
    }

    /// Visits the records of the subtree at `group_index` whose parent is
    /// `parent`: the group's own records, each placed among its child groups
    /// by the children composed before it, and the roots of each child whose
    /// first record has that parent. A child whose first record has another
    /// parent sits inside a node of this subtree, and so do all its roots.
    pub(in crate::slot) fn try_for_each_root_in<B>(
        &self,
        group_index: usize,
        parent: Option<NodeId>,
        f: &mut impl FnMut(NodeId) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let Some(group) = self.groups.get(group_index) else {
            return ControlFlow::Continue(());
        };
        let own = self.own_node_records(group);
        let mut child_nodes = group
            .subtree_node_count
            .saturating_sub(self.group_side.node_len(group));
        let mut next_own = 0;
        if child_nodes > 0 {
            let end = group_index.saturating_add(group.subtree_len as usize);
            let mut child_index = group_index + 1;
            let mut children_before = 0;
            while child_nodes > 0 && child_index < end {
                while let Some(record) = own.get(next_own).filter(|record| {
                    self.group_side.node_child_groups_before(record) <= children_before
                }) {
                    if record.parent_id.get() == parent {
                        f(record.id())?;
                    }
                    next_own += 1;
                }
                let Some(child) = self.groups.get(child_index) else {
                    log::error!(
                        "slot table stopped root-node collection at missing child group index {child_index}"
                    );
                    break;
                };
                if child.subtree_node_count > 0 {
                    let first_parent = self
                        .subtree_first_record_at(child_index)
                        .map(|record| record.parent_id.get());
                    if first_parent == Some(parent) {
                        self.try_for_each_root_in(child_index, parent, f)?;
                    }
                    child_nodes = child_nodes.saturating_sub(child.subtree_node_count);
                }
                children_before += 1;
                child_index += (child.subtree_len as usize).max(1);
            }
        }
        for record in &own[next_own..] {
            if record.parent_id.get() == parent {
                f(record.id())?;
            }
        }
        ControlFlow::Continue(())
    }

    #[cfg(any(test, debug_assertions))]
    fn debug_assert_roots_in_emission_order(&self, group_index: usize, parent: Option<NodeId>) {
        if !crate::slot::slot_validation_diagnostics_enabled() {
            return;
        }
        let Some(group) = self.groups.get(group_index) else {
            return;
        };
        let end = group_index.saturating_add(group.subtree_len as usize);
        let records = self
            .groups
            .get(group_index..end)
            .unwrap_or_default()
            .iter()
            .flat_map(|group| self.own_node_records(group).iter().copied())
            .collect::<Vec<_>>();
        let mut emitted = Vec::new();
        let ControlFlow::Continue(()) = self.try_for_each_root_in(group_index, parent, &mut |id| {
            emitted.push(id);
            ControlFlow::<Infallible>::Continue(())
        });
        let mut stored: Vec<_> = super::super::types::root_node_ids(&records).collect();
        emitted.sort_unstable();
        stored.sort_unstable();
        assert_eq!(
            emitted, stored,
            "the roots found in emission order must be the subtree's root records"
        );
    }
}

const IN_PLACE_BIT: u32 = 1 << 31;
const INDEX_MASK: u32 = IN_PLACE_BIT - 1;

#[cold]
#[inline(never)]
fn packed_index_overflow(index: usize) -> ! {
    panic!("found node record index {index} exceeded packed range");
}

#[inline]
fn pack_found_index(index: usize, mode_bit: u32) -> std::num::NonZeroU32 {
    let Ok(raw) = u32::try_from(index) else {
        packed_index_overflow(index);
    };
    if raw >= INDEX_MASK {
        packed_index_overflow(index);
    }
    let shifted = (raw & INDEX_MASK) + 1;
    std::num::NonZeroU32::new(shifted | mode_bit).unwrap_or(std::num::NonZeroU32::MIN)
}

/// A node record of the open group that a node emitted again may adopt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FoundNodeRecord {
    id: u32,
    pub(crate) generation: u32,
    slot_parent: PackedNodeId,
    packed_index_and_mode: std::num::NonZeroU32,
}

const _: () = assert!(
    size_of::<FoundNodeRecord>() == 16,
    "FoundNodeRecord fits in two 64-bit registers"
);
const _: () = assert!(
    size_of::<Option<FoundNodeRecord>>() == size_of::<FoundNodeRecord>(),
    "Option<FoundNodeRecord> uses the NonZeroU32 niche"
);

impl FoundNodeRecord {
    #[inline]
    pub(in crate::slot) fn in_place(index: usize, record: &NodeRecord) -> Self {
        Self {
            id: record.raw_id(),
            generation: record.generation,
            slot_parent: record.parent_id,
            packed_index_and_mode: pack_found_index(index, IN_PLACE_BIT),
        }
    }

    #[inline]
    pub(in crate::slot) fn adopt(index: usize, record: &NodeRecord) -> Self {
        Self {
            id: record.raw_id(),
            generation: record.generation,
            slot_parent: PackedNodeId::NONE,
            packed_index_and_mode: pack_found_index(index, 0),
        }
    }

    #[inline]
    pub(crate) fn id(self) -> NodeId {
        NodeId(self.id as usize)
    }

    #[inline]
    pub(in crate::slot) fn index(self) -> usize {
        ((self.packed_index_and_mode.get() & INDEX_MASK) - 1) as usize
    }

    #[inline]
    pub(crate) fn is_in_place(self) -> bool {
        (self.packed_index_and_mode.get() & IN_PLACE_BIT) != 0
    }

    #[inline]
    pub(crate) fn matches_attached_parent(self, parent_id: Option<NodeId>) -> bool {
        self.is_in_place() && self.slot_parent.matches(parent_id)
    }
}

impl SlotWriteSession<'_> {
    fn open_node_group(&self) -> Option<(usize, usize)> {
        let frame = self.state.group_stack.last()?;
        let group_index = self
            .table
            .open_group_index(frame.group_anchor, frame.group_index)?;
        Some((group_index, frame.node_cursor))
    }

    pub(crate) fn record_node_with_parent(
        &mut self,
        id: NodeId,
        generation: u32,
        parent_id: Option<NodeId>,
        source: crate::Key,
    ) -> NodeSlotUpdate {
        let source = self.state.mix_branch_fold(source);
        let Some(frame) = self.state.group_stack.last_mut() else {
            log::error!(
                "slot writer record_node_with_parent called with an empty group stack; id={id}"
            );
            return NodeSlotUpdate::Inserted { id, generation };
        };
        let (group_anchor, node_cursor, ended_children) =
            (frame.group_anchor, frame.node_cursor, frame.ended_children);
        let (result, deferred) = match self.table.open_group_index(group_anchor, frame.group_index)
        {
            Some(group_index) => self.table.record_node_at(
                group_index,
                node_cursor,
                super::super::nodes::NodeRecordWrite {
                    record: NodeRecord::active(id, parent_id, generation, ended_children),
                    source,
                    child_groups_before: ended_children,
                },
                super::super::table::mutation::AncestorSpans::DeferToFrame,
            ),
            None => {
                log::error!(
                    "slot table ignored node record for stale owner anchor {group_anchor:?}; node id={id}"
                );
                (NodeSlotUpdate::Inserted { id, generation }, false)
            }
        };
        frame.advance_node_cursor();
        if deferred {
            frame.pending_ancestor_nodes = frame.pending_ancestor_nodes.saturating_add(1);
            self.state.has_pending_ancestor_spans = true;
        }
        result
    }

    pub(crate) fn peek_node_for_emit(
        &mut self,
        source: crate::Key,
        skip_matches: usize,
    ) -> Option<FoundNodeRecord> {
        let frame = self.state.group_stack.last()?;
        if frame.old_node_len == 0 {
            return None;
        }
        let group_index = self
            .table
            .open_group_index(frame.group_anchor, frame.group_index)?;
        let (node_cursor, ended_children) = (frame.node_cursor, frame.ended_children);
        let mixed = self.state.mix_branch_fold(source);
        let found = self.table.peek_node_for_emit_at(
            group_index,
            node_cursor,
            mixed,
            ended_children,
            skip_matches,
        )?;
        if found.is_in_place()
            && let Some(frame) = self.state.group_stack.last_mut()
        {
            frame.advance_node_cursor();
        }
        Some(found)
    }

    pub(crate) fn rewind_node_cursor(&mut self) {
        if let Some(frame) = self.state.group_stack.last_mut() {
            frame.node_cursor = frame.node_cursor.saturating_sub(1);
        }
    }

    /// Moves `found` to the node cursor and records its node there.
    pub(crate) fn adopt_node_record(
        &mut self,
        found: FoundNodeRecord,
        parent_id: Option<NodeId>,
        source: crate::Key,
    ) -> NodeSlotUpdate {
        let found_index = found.index();
        if let Some((group_index, cursor)) = self.open_node_group()
            && found_index > cursor
        {
            self.table
                .rotate_node_record_to_cursor_at(group_index, found_index, cursor);
        }
        self.record_node_with_parent(found.id(), found.generation, parent_id, source)
    }

    #[cfg(test)]
    pub(crate) fn current_node_record(&mut self) -> Option<(NodeId, u32, crate::Key)> {
        let frame = self.state.group_stack.last()?;
        self.table
            .node_identity_at_cursor(frame.group_anchor, frame.node_cursor)
    }
}
