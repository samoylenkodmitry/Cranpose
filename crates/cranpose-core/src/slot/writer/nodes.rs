use std::{convert::Infallible, ops::ControlFlow};

use super::super::{
    GroupRecord, NodeRecord, NodeSlotUpdate, RootNodeIds, SlotTable, SlotWriteSession,
};
use crate::NodeId;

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

/// A node record of the open group that a node emitted again may adopt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FoundNodeRecord {
    index: usize,
    pub(crate) id: NodeId,
    pub(crate) generation: u32,
}

// Whether in-place cursor reuse may advance immediately for an unmoved emit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InPlaceParent {
    Disabled,
    Hint(Option<NodeId>),
}

// Result of inspecting the open group's node records before emitting a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PeekNodeOutcome {
    Missing,
    Adopt(FoundNodeRecord),
    ReusedInPlace(FoundNodeRecord),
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

    /// The `skip_matches`th node record at or after the node cursor that a
    /// node emitted from `source` left.
    pub(crate) fn peek_node_record_by_source(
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
        let mixed = self.state.mix_branch_fold(source);
        let (index, id, generation) = self.table.find_node_record_by_source_at(
            group_index,
            frame.node_cursor,
            mixed,
            skip_matches,
        )?;
        Some(FoundNodeRecord {
            index,
            id,
            generation,
        })
    }

    // Inspects the current cursor for an unmoved in-place node reuse, advancing
    // `node_cursor` when `source`, `parent_hint`, lifecycle, and child-group placement
    // already match the recorded slot.
    pub(crate) fn peek_and_reuse_in_place(
        &mut self,
        source: crate::Key,
        parent_hint: Option<NodeId>,
    ) -> Option<FoundNodeRecord> {
        let frame = self.state.group_stack.last()?;
        if frame.old_node_len == 0 {
            return None;
        }
        let group_index = self
            .table
            .open_group_index(frame.group_anchor, frame.group_index)?;
        let mixed = self.state.mix_branch_fold(source);
        let index = frame.node_cursor;
        let (id, generation) = self.table.peek_in_place_node_at(
            group_index,
            index,
            mixed,
            parent_hint,
            frame.ended_children,
        )?;
        if let Some(frame) = self.state.group_stack.last_mut() {
            frame.advance_node_cursor();
        }
        Some(FoundNodeRecord {
            index,
            id,
            generation,
        })
    }

    pub(crate) fn peek_node_for_emit(
        &mut self,
        source: crate::Key,
        skip_matches: usize,
        in_place: InPlaceParent,
    ) -> PeekNodeOutcome {
        if skip_matches == 0
            && let InPlaceParent::Hint(parent_hint) = in_place
            && let Some(found) = self.peek_and_reuse_in_place(source, parent_hint)
        {
            return PeekNodeOutcome::ReusedInPlace(found);
        }
        match self.peek_node_record_by_source(source, skip_matches) {
            Some(found) => PeekNodeOutcome::Adopt(found),
            None => PeekNodeOutcome::Missing,
        }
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
        if let Some((group_index, cursor)) = self.open_node_group()
            && found.index > cursor
        {
            self.table
                .rotate_node_record_to_cursor_at(group_index, found.index, cursor);
        }
        self.record_node_with_parent(found.id, found.generation, parent_id, source)
    }

    #[cfg(test)]
    pub(crate) fn current_node_record(&mut self) -> Option<(NodeId, u32, crate::Key)> {
        let frame = self.state.group_stack.last()?;
        self.table
            .node_identity_at_cursor(frame.group_anchor, frame.node_cursor)
    }
}
