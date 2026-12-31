use super::{
    super::{
        ActiveGroupId, ActiveSubtreeRoot, ChildCursor, DetachedSubtree, GroupKey, GroupKeySeed,
        GroupStart, GroupStartKind, SlotTable, SlotWriteSession,
        table::insert_run::ParkedChildLookup,
    },
    SlotWriteSessionState,
};
use crate::{AnchorId, NodeId, RecomposeScope};

enum ActiveChildResolution {
    ReuseExpected { anchor: AnchorId },
    MoveLaterSibling { root: ActiveSubtreeRoot },
    InsertNew,
}

struct StartedGroup {
    anchor: AnchorId,
    kind: GroupStartKind,
}

impl SlotTable {
    // Applies any deferred strict-ancestor group/node span updates held on
    // open frames so every ancestor `GroupRecord` matches the live table.
    #[inline]
    pub(crate) fn flush_pending_ancestor_spans(&mut self, state: &mut SlotWriteSessionState) {
        if state.has_pending_ancestor_spans {
            self.flush_pending_ancestor_spans_slow(state);
        }
    }

    #[cold]
    #[inline(never)]
    fn flush_pending_ancestor_spans_slow(&mut self, state: &mut SlotWriteSessionState) {
        let mut carry_groups: u32 = 0;
        let mut carry_nodes: u32 = 0;
        for depth in (0..state.group_stack.len()).rev() {
            let (anchor, index, pending_groups, pending_nodes) = {
                let frame = &mut state.group_stack[depth];
                let pg = std::mem::take(&mut frame.pending_ancestor_groups);
                let pn = std::mem::take(&mut frame.pending_ancestor_nodes);
                (frame.group_anchor, frame.group_index, pg, pn)
            };
            if (carry_groups | carry_nodes) != 0 {
                if let Some(group_index) = self.open_group_index(anchor, index) {
                    self.add_group_span_deltas(group_index, carry_groups, carry_nodes);
                } else {
                    self.adjust_ancestor_group_spans(
                        anchor,
                        i64::from(carry_groups),
                        i64::from(carry_nodes),
                    );
                }
            }
            carry_groups = carry_groups.saturating_add(pending_groups);
            carry_nodes = carry_nodes.saturating_add(pending_nodes);
        }
        if (carry_groups | carry_nodes) != 0
            && !state.group_stack.is_empty()
            && let Some(root_index) = self.open_group_index(
                state.group_stack[0].group_anchor,
                state.group_stack[0].group_index,
            )
        {
            let above_root = self.groups[root_index].parent_anchor;
            self.adjust_ancestor_group_spans(
                above_root,
                i64::from(carry_groups),
                i64::from(carry_nodes),
            );
        }
        state.has_pending_ancestor_spans = false;
    }

    #[inline]
    pub(in crate::slot) fn add_group_span_deltas(
        &mut self,
        group_index: usize,
        groups_delta: u32,
        nodes_delta: u32,
    ) {
        let group = &mut self.groups[group_index];
        if let Some(next_len) = group.subtree_len.checked_add(groups_delta)
            && let Some(next_nodes) = group.subtree_node_count.checked_add(nodes_delta)
        {
            group.subtree_len = next_len;
            group.subtree_node_count = next_nodes;
            return;
        }
        self.add_group_span_deltas_overflow(group_index, groups_delta, nodes_delta);
    }

    #[cold]
    #[inline(never)]
    fn add_group_span_deltas_overflow(
        &mut self,
        group_index: usize,
        groups_delta: u32,
        nodes_delta: u32,
    ) {
        let group = &mut self.groups[group_index];
        if groups_delta != 0 {
            group.subtree_len = super::super::checked_u32_delta(
                group.subtree_len,
                super::super::CheckedU32Delta::from_i64(
                    i64::from(groups_delta),
                    "active group subtree span",
                ),
                1,
                "active group subtree span",
            );
        }
        if nodes_delta != 0 {
            group.subtree_node_count = super::super::checked_u32_delta(
                group.subtree_node_count,
                super::super::CheckedU32Delta::from_i64(
                    i64::from(nodes_delta),
                    "active group subtree node count",
                ),
                0,
                "active group subtree node count",
            );
        }
    }

    fn open_group_frame(
        &mut self,
        state: &mut SlotWriteSessionState,
        anchor: AnchorId,
        index_hint: usize,
    ) -> Option<usize> {
        let Some(group_index) = self
            .open_group_index(anchor, index_hint)
            .or_else(|| self.recover_group_index_from_recorded_anchor(anchor))
        else {
            log::error!("slot writer could not open group frame for inactive anchor {anchor:?}");
            return None;
        };
        state.push_group_frame(
            anchor,
            group_index,
            self.group_payload_len_at(group_index),
            self.group_node_len_at(group_index),
        );
        Some(group_index)
    }
}

impl SlotWriteSession<'_> {
    #[inline]
    pub(crate) fn top_group_has_old_nodes(&self) -> bool {
        self.state.top_group_has_old_nodes()
    }

    #[inline(always)]
    fn open_started_group(
        &mut self,
        anchor: AnchorId,
        index_hint: usize,
        kind: GroupStartKind,
    ) -> Option<GroupStart<ActiveGroupId>> {
        let group_index = self
            .table
            .open_group_frame(self.state, anchor, index_hint)?;
        let scope = self.table.group_scope_at_index(group_index);
        let Some(group) = self.table.active_group_id_at_index(group_index) else {
            log::error!(
                "slot writer could not create active group handle for group index {group_index}"
            );
            return None;
        };
        Some(GroupStart {
            group,
            anchor,
            scope,
            kind,
        })
    }

    fn open_parent_index(&self) -> Option<usize> {
        let frame = self.state.group_stack.last()?;
        self.table
            .open_group_index(frame.group_anchor, frame.group_index)
    }

    fn discard_stale_group_frames(&mut self) {
        while let Some((group_anchor, group_index)) = self
            .state
            .group_stack
            .last()
            .map(|frame| (frame.group_anchor, frame.group_index))
        {
            if self
                .table
                .open_group_index(group_anchor, group_index)
                .is_some()
            {
                return;
            }
            log::error!(
                "slot writer discarded stale group frame before beginning a child for anchor {group_anchor:?}"
            );
            // A frame closed without its body's finish may root the insert run.
            self.table.flush_pending_ancestor_spans(self.state);
            self.settle_insert_run();
            if self.state.pop_group_frame().is_none() {
                return;
            }
        }
    }

    #[inline(always)]
    fn restore_started_group(
        &mut self,
        key: GroupKey,
        detached: DetachedSubtree,
        parent_node: Option<NodeId>,
    ) -> Option<GroupStart<ActiveGroupId>> {
        self.reattach_started_group(key, detached, parent_node, GroupStartKind::Restored)
    }

    fn reattach_started_group(
        &mut self,
        key: GroupKey,
        detached: DetachedSubtree,
        parent_node: Option<NodeId>,
        kind: GroupStartKind,
    ) -> Option<GroupStart<ActiveGroupId>> {
        self.settle_insert_run();
        let parent_anchor = self.state.current_parent_anchor();
        let insert_index = self.state.current_child_cursor();
        self.table.flush_pending_ancestor_spans(self.state);
        let cursor = ChildCursor::new(parent_anchor, insert_index);
        match self
            .table
            .restore_subtree(cursor, key, detached, parent_node)
        {
            Ok(anchor) => self.open_started_group(anchor, insert_index, kind),
            Err(detached) => {
                log::error!(
                    "slot writer rejected detached subtree restore at parent={parent_anchor:?} child_index={insert_index}"
                );
                self.state.queue_rejected_restore_subtree(detached);
                None
            }
        }
    }

    /// The key of the next child group `seed` begins. An unkeyed group takes
    /// its sibling ordinal here, so [`Self::begin_group`] must follow with
    /// this key.
    pub(crate) fn reserve_group_key(&mut self, seed: GroupKeySeed) -> GroupKey {
        self.state.reserve_group_key(seed)
    }

    fn recover_malformed_group_start(
        &mut self,
        key: GroupKey,
        rejected_anchor: AnchorId,
    ) -> GroupStart<ActiveGroupId> {
        self.discard_stale_group_frames();
        let parent_anchor = self.state.current_parent_anchor();
        let siblings = self.table.direct_child_range(parent_anchor);
        let insert_index = siblings.start();
        log::error!(
            "slot writer recovered malformed group start for key {key:?}; rejected_anchor={rejected_anchor:?} parent={parent_anchor:?} fallback_child_index={insert_index}"
        );
        self.state.restart_parent_children(insert_index);
        let fallback_cursor = ChildCursor::new(parent_anchor, insert_index);
        let anchor = self.table.insert_new_group(fallback_cursor, key);
        if let Some(started) =
            self.open_started_group(anchor, insert_index, GroupStartKind::Inserted)
        {
            return started;
        }

        self.table.flush_pending_ancestor_spans(self.state);
        self.settle_insert_run();
        while self.state.pop_group_frame().is_some() {}
        let root_insert_index = self.table.group_count();
        self.state.restart_parent_children(root_insert_index);
        let root_anchor = self
            .table
            .insert_new_group(ChildCursor::new(AnchorId::INVALID, root_insert_index), key);
        if let Some(started) =
            self.open_started_group(root_anchor, root_insert_index, GroupStartKind::Inserted)
        {
            return started;
        }

        log::error!(
            "slot writer could not recover malformed group start for key {key:?}; returning inert group handle"
        );
        GroupStart {
            group: ActiveGroupId::new(0, 0),
            anchor: AnchorId::INVALID,
            scope: None,
            kind: GroupStartKind::Inserted,
        }
    }

    pub(crate) fn retained_restore_ready(
        &mut self,
        key: GroupKey,
        subtree: &mut DetachedSubtree,
    ) -> bool {
        if !self.table.holds_anchors_of(subtree) && !self.table.adopt_detached_subtree(subtree) {
            log::error!(
                "slot table could not issue its own anchors for a subtree arriving from another slot table for key {key:?}"
            );
            return false;
        }
        self.settle_insert_run();
        let parent_anchor = self.state.current_parent_anchor();
        let insert_index = self.state.current_child_cursor();
        let cursor = ChildCursor::new(parent_anchor, insert_index);
        self.table.subtree_restore_ready(cursor, key, subtree)
    }

    #[inline]
    pub(crate) fn settle_insert_run(&mut self) {
        self.table.settle_insert_run();
        self.state.clear_insert_run();
    }

    #[cold]
    #[inline(never)]
    fn resolve_parked_child(
        &mut self,
        cursor: ChildCursor,
        key: GroupKey,
    ) -> Option<ActiveChildResolution> {
        match self.table.parked_child_lookup(cursor.parent(), key) {
            ParkedChildLookup::FrontMatch => {
                if let Some(anchor) = self.table.stream_front_group() {
                    if !self.table.has_insert_run() {
                        self.state.clear_insert_run();
                    }
                    return Some(ActiveChildResolution::ReuseExpected { anchor });
                }
                self.state.clear_insert_run();
                None
            }
            ParkedChildLookup::LaterSibling => {
                self.settle_insert_run();
                None
            }
            ParkedChildLookup::Absent => Some(ActiveChildResolution::InsertNew),
        }
    }

    fn resolve_active_child(
        &mut self,
        cursor: ChildCursor,
        key: GroupKey,
    ) -> ActiveChildResolution {
        if self.table.insert_run_is_parked()
            && cursor.index() == self.table.group_count()
            && let Some(resolved) = self.resolve_parked_child(cursor, key)
        {
            return resolved;
        }
        let siblings = match self.open_parent_index() {
            Some(parent_index) => self
                .table
                .direct_child_range_at(cursor.parent(), parent_index),
            None => self.table.direct_child_range(cursor.parent()),
        };
        let Some(expected_group) = self.table.direct_child_sibling_record_in(siblings, cursor)
        else {
            return ActiveChildResolution::InsertNew;
        };

        if expected_group.key == key {
            if self.table.insert_run_is_parked() {
                self.settle_insert_run();
            } else if self.table.has_insert_run() {
                self.table.advance_in_place_run();
                self.state.clear_insert_run();
            }
            return ActiveChildResolution::ReuseExpected {
                anchor: expected_group.anchor,
            };
        }

        let search_start = self.group_subtree_end(cursor.index(), "later sibling search start");
        self.state
            .find_later_sibling(self.table, cursor.parent(), key, search_start)
            .map_or(ActiveChildResolution::InsertNew, |root| {
                if self.table.has_insert_run() {
                    self.settle_insert_run();
                }
                ActiveChildResolution::MoveLaterSibling { root }
            })
    }

    fn materialize_group_at_cursor(
        &mut self,
        cursor: ChildCursor,
        key: GroupKey,
        resolution: &ActiveChildResolution,
    ) -> StartedGroup {
        match *resolution {
            ActiveChildResolution::ReuseExpected { anchor } => StartedGroup {
                anchor,
                kind: GroupStartKind::Reused,
            },
            ActiveChildResolution::MoveLaterSibling { root } => {
                self.table.flush_pending_ancestor_spans(self.state);
                self.table
                    .move_later_sibling_subtree_to_cursor(root, cursor);
                StartedGroup {
                    anchor: root.anchor(),
                    kind: GroupStartKind::Moved,
                }
            }
            ActiveChildResolution::InsertNew => {
                let ancestor_spans = if self
                    .state
                    .group_stack
                    .last()
                    .is_some_and(|frame| frame.group_anchor == cursor.parent())
                {
                    super::super::table::mutation::AncestorSpans::DeferToFrame
                } else {
                    super::super::table::mutation::AncestorSpans::UpdateNow
                };
                let (anchor, deferred) =
                    self.table
                        .insert_new_group_inner(cursor, key, ancestor_spans);
                if deferred && let Some(parent) = self.state.group_stack.last_mut() {
                    parent.pending_ancestor_groups =
                        parent.pending_ancestor_groups.saturating_add(1);
                    self.state.has_pending_ancestor_spans = true;
                }
                StartedGroup {
                    anchor,
                    kind: GroupStartKind::Inserted,
                }
            }
        }
    }

    pub(crate) fn begin_recompose_at_scope(
        &mut self,
        scope: &RecomposeScope,
    ) -> Option<ActiveGroupId> {
        self.settle_insert_run();
        self.table.flush_pending_ancestor_spans(self.state);
        let group = self.table.active_group_for_scope(scope)?;
        let anchor = self.table.try_active_group_anchor(group)?;
        self.table
            .open_group_frame(self.state, anchor, group.index())?;
        Some(group)
    }

    /// The first root node of the open group's subtree.
    pub(crate) fn open_group_first_root_node(&self) -> Option<NodeId> {
        let group_index = self.open_parent_index()?;
        self.table.first_subtree_root_node_id_at(group_index)
    }

    // What the composition emitted in `parent` before the open group.
    pub(crate) fn open_group_root_before(
        &self,
        parent: NodeId,
    ) -> Option<super::super::RootBefore> {
        let group_index = self.open_parent_index()?;
        self.table.root_before_group(group_index, parent)
    }

    pub(crate) fn begin_group(
        &mut self,
        key: GroupKey,
        restored: Option<Box<DetachedSubtree>>,
        parent_node: Option<NodeId>,
    ) -> GroupStart<ActiveGroupId> {
        if restored.is_none()
            && let Some(started) = self.begin_expected_or_append_group(key)
        {
            return started;
        }
        self.begin_group_slow(key, restored, parent_node)
    }

    #[cold]
    #[inline(never)]
    fn begin_group_slow(
        &mut self,
        key: GroupKey,
        restored: Option<Box<DetachedSubtree>>,
        parent_node: Option<NodeId>,
    ) -> GroupStart<ActiveGroupId> {
        self.discard_stale_group_frames();
        let cursor = ChildCursor::new(
            self.state.current_parent_anchor(),
            self.state.current_child_cursor(),
        );
        let resolution = restored
            .is_none()
            .then(|| self.resolve_active_child(cursor, key));

        self.state.consume_group_key(&key);

        if let Some(restored) = restored
            && let Some(started) = self.restore_started_group(key, *restored, parent_node)
        {
            return started;
        }

        let resolution = resolution.unwrap_or_else(|| self.resolve_active_child(cursor, key));
        let started = self.materialize_group_at_cursor(cursor, key, &resolution);
        let Some(start) = self.open_started_group(started.anchor, cursor.index(), started.kind)
        else {
            return self.recover_malformed_group_start(key, started.anchor);
        };
        // A group appended at the end, as every group of a first
        // composition is, moves no record.
        if start.kind == GroupStartKind::Inserted
            && start.group.index() + 1 < self.table.group_count()
            && !self.table.insert_run_is_parked()
        {
            self.start_insert_run(start.group.index() + 1);
        }
        start
    }

    // Starts or resumes a pass-scoped insert run waiting on `tail_index`.
    #[inline(never)]
    fn start_insert_run(&mut self, tail_index: usize) {
        let tail_anchor = self.table.groups[tail_index].anchor;
        self.table.open_or_continue_insert_run(tail_anchor);
        if self.table.insert_run_needs_slow_begin() {
            self.state.note_insert_run();
        } else {
            self.state.clear_insert_run();
        }
    }

    // Opens the group at the writer's cursor when it matches `key`, or appends
    // a fresh group directly when the cursor is at the end of the table with no
    // active insert run (100% of initial composition).
    fn begin_expected_or_append_group(
        &mut self,
        key: GroupKey,
    ) -> Option<GroupStart<ActiveGroupId>> {
        if self.state.needs_slow_begin_group() {
            return None;
        }
        let groups_len = self.table.groups.len();
        let (parent_index, parent_anchor, cursor, next_depth) = match self.state.group_stack.last()
        {
            Some(frame) => {
                let parent = self.table.groups.get(frame.group_index)?;
                if parent.anchor != frame.group_anchor {
                    return None;
                }
                let cursor = frame.next_child_index;
                let parent_end = frame.group_index + parent.subtree_len as usize;
                if cursor > parent_end {
                    return None;
                }
                (
                    Some(frame.group_index),
                    frame.group_anchor,
                    cursor,
                    parent.checked_next_depth(),
                )
            }
            None => (
                None,
                AnchorId::INVALID,
                self.state.root.next_child_index,
                Some(0),
            ),
        };
        let (anchor, group_index, generation, payload_len, node_len, scope, kind) = if cursor
            == groups_len
        {
            if !self.table.anchors.can_allocate() {
                return None;
            }
            let depth = next_depth?;
            self.state.consume_group_key(&key);
            let (anchor, insert_index, generation) =
                self.table
                    .append_fresh_group(parent_index, parent_anchor, key, depth)?;
            if let Some(parent) = self.state.group_stack.last_mut() {
                parent.pending_ancestor_groups = parent.pending_ancestor_groups.saturating_add(1);
                self.state.has_pending_ancestor_spans = true;
            }
            (
                anchor,
                insert_index,
                generation,
                0,
                0,
                None,
                GroupStartKind::Inserted,
            )
        } else {
            let record = self.table.groups.get(cursor)?;
            if record.parent_anchor != parent_anchor
                || !record.matches_key(&key, &self.table.explicit_keys)
            {
                return None;
            }
            let anchor = record.anchor;
            let generation = record.generation;
            let payload_len = record.payload_len as usize;
            let node_len = self.table.group_side.node_len(record) as usize;
            let scope = record.scope.clone();
            self.state.consume_group_key(&key);
            (
                anchor,
                cursor,
                generation,
                payload_len,
                node_len,
                scope,
                GroupStartKind::Reused,
            )
        };
        self.state
            .push_group_frame(anchor, group_index, payload_len, node_len);
        Some(GroupStart {
            group: ActiveGroupId::new(group_index, generation),
            anchor,
            scope,
            kind,
        })
    }

    pub(crate) fn end_group(&mut self) {
        let Some((group_anchor, opened_index, pending_groups, pending_nodes)) =
            self.state.pop_group_frame()
        else {
            log::error!("slot writer end_group called with an empty group stack");
            return;
        };
        let Some(group_index) = self.table.open_group_index(group_anchor, opened_index) else {
            log::error!("slot writer end_group ignored stale group frame anchor {group_anchor:?}");
            return;
        };
        let group = &self.table.groups[group_index];
        let subtree_len = group.subtree_len as usize;
        let parent_anchor = group.parent_anchor;
        let subtree_end = match group_index
            .checked_add(subtree_len)
            .filter(|&end| end <= self.table.groups.len())
        {
            Some(end) => end,
            None => self.group_subtree_end(group_index, "group end cursor advance"),
        };
        if let Some(parent) = self.state.group_stack.last_mut() {
            if (pending_groups | pending_nodes) != 0 {
                if let Some(parent_index) = self
                    .table
                    .open_group_index(parent.group_anchor, parent.group_index)
                {
                    self.table
                        .add_group_span_deltas(parent_index, pending_groups, pending_nodes);
                    parent.pending_ancestor_groups = parent
                        .pending_ancestor_groups
                        .saturating_add(pending_groups);
                    parent.pending_ancestor_nodes =
                        parent.pending_ancestor_nodes.saturating_add(pending_nodes);
                } else {
                    self.table.adjust_ancestor_group_spans(
                        parent_anchor,
                        i64::from(pending_groups),
                        i64::from(pending_nodes),
                    );
                }
            }
            parent.next_child_index = subtree_end;
            parent.ended_children = parent.ended_children.saturating_add(1);
        } else {
            if (pending_groups | pending_nodes) != 0 {
                self.table.adjust_ancestor_group_spans(
                    parent_anchor,
                    i64::from(pending_groups),
                    i64::from(pending_nodes),
                );
            }
            self.state.has_pending_ancestor_spans = false;
            self.state.root.next_child_index = subtree_end;
        }
    }

    pub(crate) fn skip_group(&mut self) {
        let Some((group_anchor, opened_index)) = self
            .state
            .group_stack
            .last()
            .map(|frame| (frame.group_anchor, frame.group_index))
        else {
            log::error!("slot writer skip_group called with an empty group stack");
            return;
        };
        let Some(group_index) = self.table.open_group_index(group_anchor, opened_index) else {
            log::error!("slot writer skip_group ignored stale group frame anchor {group_anchor:?}");
            return;
        };
        if self.table.insert_run_is_parked() {
            self.table.stream_parked_subtree_for(group_index);
            if !self.table.has_insert_run() {
                self.state.clear_insert_run();
            }
        }
        let subtree_end = self.group_subtree_end(group_index, "group skip cursor advance");
        let Some(frame) = self.state.group_stack.last_mut() else {
            log::error!("slot writer skip_group lost its active group frame before cursor advance");
            return;
        };
        frame.skip_to_existing_group_end(subtree_end);
    }

    /// Skips the open group's body and ends the group, as `skip_group`,
    /// `finish_group_body` and `end_group` would one after another, and
    /// gives `attach_root` each of the group's root nodes.
    pub(crate) fn skip_and_end_group(&mut self, attach_root: impl FnMut(NodeId)) {
        let Some((group_anchor, opened_index, pending_groups, pending_nodes)) =
            self.state.pop_group_frame()
        else {
            log::error!("slot writer skip_and_end_group called with an empty group stack");
            return;
        };
        debug_assert_eq!(
            pending_groups | pending_nodes,
            0,
            "a skipped group inserts neither child groups nor nodes"
        );
        let Some(group_index) = self.table.open_group_index(group_anchor, opened_index) else {
            log::error!(
                "slot writer skip_and_end_group ignored stale group frame anchor {group_anchor:?}"
            );
            return;
        };
        if self.table.insert_run_is_parked() {
            self.table.stream_parked_subtree_for(group_index);
            if !self.table.has_insert_run() {
                self.state.clear_insert_run();
            }
        }
        self.table
            .for_each_subtree_root_node_id_at(group_index, attach_root);
        let subtree_end = self.group_subtree_end(group_index, "group skip cursor advance");
        self.state.advance_parent_after_child(subtree_end);
    }

    pub(crate) fn set_group_scope(&mut self, group: ActiveGroupId, scope: RecomposeScope) -> bool {
        self.table.assign_active_group_scope(group, scope)
    }

    pub(crate) fn end_recompose(&mut self) {
        self.end_group();
    }

    fn group_subtree_end(&self, group_index: usize, operation: &'static str) -> usize {
        self.table.group_subtree_range_at_index(group_index).map_or_else(
            || {
                let fallback_end = group_index.saturating_add(1).min(self.table.group_count());
                log::error!(
                    "slot writer found the stored span of group index {group_index} outside the active groups during {operation}; using fallback end {fallback_end}"
                );
                fallback_end
            },
            |range| range.as_group_range().end(),
        )
    }
}
