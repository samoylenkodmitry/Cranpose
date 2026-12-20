use super::{
    super::{
        ChildCursor, DetachedSubtree, FinishGroupResult, RootNodeIds, SlotLifecycleCoordinator,
        SlotTable, SlotWriteSession,
    },
    SlotWriteSessionState,
    frames::FrameBody,
};
use crate::AnchorId;

struct GroupLeftovers {
    payloads: bool,
    nodes: bool,
    children: bool,
}

impl SlotTable {
    fn detach_unvisited_children_internal(
        &mut self,
        state: &mut SlotWriteSessionState,
    ) -> Vec<DetachedSubtree> {
        let (parent_anchor, next_child_index) = {
            let Some(frame) = state.group_stack.last() else {
                log::error!(
                    "slot writer detach_unvisited_children called with an empty group stack"
                );
                return Vec::new();
            };
            (frame.group_anchor, frame.next_child_index)
        };
        let cursor = ChildCursor::new(parent_anchor, next_child_index);
        let detached_children = self.detach_subtrees_at_cursor(cursor);
        if !detached_children.is_empty() || state.has_insert_run() {
            self.sync_state_insert_run(state);
        }
        state.note_detached_subtrees(&detached_children);
        detached_children
    }

    #[cold]
    #[inline(never)]
    fn sync_state_insert_run(&self, state: &mut SlotWriteSessionState) {
        if self.insert_run_needs_slow_begin() {
            state.note_insert_run();
        } else {
            state.clear_insert_run();
        }
    }

    fn open_group_leftovers(
        &self,
        group_anchor: AnchorId,
        group_index: usize,
        payload_cursor: usize,
        node_cursor: usize,
        next_child_index: usize,
    ) -> GroupLeftovers {
        let Some(group) = self
            .open_group_index(group_anchor, group_index)
            .and_then(|index| self.groups.get(index).map(|group| (index, group)))
        else {
            return GroupLeftovers {
                payloads: true,
                nodes: true,
                children: true,
            };
        };
        let (index, group) = group;
        let children_end = index.saturating_add(group.subtree_len as usize);
        GroupLeftovers {
            payloads: payload_cursor < group.payload_len as usize,
            // A cursor short of the records leaves a tail to drop; one past
            // them counts the records that wait to join the group.
            nodes: node_cursor != self.group_side.node_len(group) as usize,
            children: index < next_child_index && next_child_index < children_end,
        }
    }

    /// Ends the open group's body. `None` when the body left nothing for the
    /// composer to handle: it ran and composed every payload, node and child
    /// the group held.
    fn finish_group_body_internal(
        &mut self,
        lifecycle: &mut SlotLifecycleCoordinator,
        state: &mut SlotWriteSessionState,
    ) -> Option<FinishGroupResult> {
        let (group_anchor, group_index, payload_cursor, node_cursor, next_child_index, body) = {
            let Some(frame) = state.group_stack.last_mut() else {
                log::error!("slot writer finish_group_body called with an empty group stack");
                return None;
            };
            if !frame.mark_body_finished() {
                return None;
            }
            if frame.untouched_since_skip() {
                return Some(FinishGroupResult {
                    root_nodes: self
                        .open_frame_root_node_ids(frame.group_anchor, frame.group_index),
                    was_skipped: true,
                    ..FinishGroupResult::empty()
                });
            }

            (
                frame.group_anchor,
                frame.group_index,
                frame.payload_cursor,
                frame.node_cursor,
                frame.next_child_index,
                frame.body(),
            )
        };
        let leftovers = self.open_group_leftovers(
            group_anchor,
            group_index,
            payload_cursor,
            node_cursor,
            next_child_index,
        );
        if !(leftovers.payloads
            | leftovers.nodes
            | leftovers.children
            | !matches!(body, FrameBody::Runs))
        {
            self.flush_payload_location_refreshes(state);
            self.debug_assert_root_valid_after_finish(state);
            return None;
        }
        let tail_nodes = leftovers.nodes
            && !self
                .open_group_index(group_anchor, group_index)
                .is_some_and(|index| self.join_late_nodes(state, index, node_cursor));
        let was_skipped = matches!(body, FrameBody::Skipped { .. });

        if leftovers.payloads {
            self.drop_payload_tail(lifecycle, state, group_anchor, payload_cursor);
        }
        self.flush_payload_location_refreshes(state);
        #[cfg(any(test, debug_assertions))]
        state.debug_assert_no_pending_payload_location_refreshes("finish_group_body");
        if !(tail_nodes | leftovers.children | was_skipped) {
            // Nothing is left for the composer: the body dropped payloads
            // only, or it ended an insert run.
            self.debug_assert_root_valid_after_finish(state);
            return None;
        }

        let mut direct_nodes = Vec::new();
        if tail_nodes {
            self.flush_pending_ancestor_spans(state);
            let removed = self.remove_group_node_tail_at_cursor(group_anchor, node_cursor);
            direct_nodes.extend(
                removed
                    .into_iter()
                    .map(|node| super::super::PendingNodeDisposal::new(node.id(), node.generation)),
            );
        }

        let detached_children = if leftovers.children {
            self.flush_pending_ancestor_spans(state);
            self.detach_unvisited_children_internal(state)
        } else {
            Vec::new()
        };
        let root_nodes = if was_skipped {
            self.open_frame_root_node_ids(group_anchor, group_index)
        } else {
            RootNodeIds::new()
        };
        state.note_removed_nodes(direct_nodes.len());
        let result = FinishGroupResult {
            detached_children,
            direct_nodes,
            root_nodes,
            was_skipped,
        };

        self.debug_assert_root_valid_after_finish(state);

        Some(result)
    }

    #[inline]
    fn debug_assert_root_valid_after_finish(&mut self, state: &mut SlotWriteSessionState) {
        #[cfg(any(test, debug_assertions))]
        if state.group_stack.len() == 1 {
            self.flush_pending_ancestor_spans(state);
            self.debug_assert_valid_after("finish_group_body");
        }
        #[cfg(not(any(test, debug_assertions)))]
        let _ = state;
    }

    // Removes the payloads the body left past its cursor and queues their
    // drops.
    fn drop_payload_tail(
        &mut self,
        lifecycle: &mut SlotLifecycleCoordinator,
        state: &mut SlotWriteSessionState,
        group_anchor: AnchorId,
        payload_cursor: usize,
    ) {
        let removed = self.remove_payload_tail_at_cursor(group_anchor, payload_cursor);
        if !removed.is_empty() {
            let removed_payload_count = removed.len();
            for payload in removed {
                lifecycle.queue_drop(payload.into_deferred_drop());
            }
            state.note_removed_payloads(removed_payload_count);
        }
    }

    fn open_frame_root_node_ids(&self, group_anchor: AnchorId, group_index: usize) -> RootNodeIds {
        let Some(group_index) = self.open_group_index(group_anchor, group_index) else {
            log::error!(
                "slot writer ignored root-node collection for stale group frame anchor {group_anchor:?}"
            );
            return RootNodeIds::new();
        };
        self.subtree_root_node_ids_at(group_index)
    }
}

impl SlotWriteSession<'_> {
    pub(crate) fn finish_group_body(&mut self) -> FinishGroupResult {
        self.finish_group_body_changes()
            .unwrap_or_else(FinishGroupResult::empty)
    }

    /// Ends the open group's body, as [`Self::finish_group_body`] does, and
    /// returns what it left for the composer to handle, or `None` when it
    /// left nothing: the body ran and composed every payload, node and child
    /// the group held.
    pub(crate) fn finish_group_body_changes(&mut self) -> Option<FinishGroupResult> {
        self.table
            .finish_group_body_internal(self.lifecycle, self.state)
    }
}
