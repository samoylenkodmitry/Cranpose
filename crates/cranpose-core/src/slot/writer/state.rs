use std::rc::Rc;

use super::{
    super::{
        BranchFolds, DetachedSubtree, NodeRecord, PendingNodeDisposal, PendingSubtreeDisposal,
        SlotPassMode, SlotTable, branch_folds::mix_fold,
    },
    frames::{GroupFrameStack, RootFrame},
};
use crate::{AnchorId, collections::map::HashMap};

#[derive(Default)]
struct PendingFinalizeCleanup {
    rejected_restore_subtrees: Vec<PendingSubtreeDisposal>,
    pending_finalize_nodes: Vec<PendingNodeDisposal>,
}

pub(crate) struct SlotWriteSessionState {
    pub(in crate::slot) root: RootFrame,
    pub(in crate::slot) group_stack: GroupFrameStack,
    // The node records open groups emitted after records of their child
    // groups, in emission order: the last ones are the top frame's, as many
    // as its node cursor stands past its group's records. A group's own
    // records sit ahead of its children's, so one such record put in place
    // moves every record of those children, and a group that emits a node
    // among each of many children, as a column of rows does, would move them
    // all again for each. The records join their group's segment together
    // when its body finishes.
    pub(in crate::slot) late_nodes: Vec<NodeRecord>,
    pub(in crate::slot) has_pending_ancestor_spans: bool,
    slow_begin_mask: u8,
    payload_location_refreshes: HashMap<AnchorId, usize>,
    pending_finalize: Option<Box<PendingFinalizeCleanup>>,
    /// The composer's open branch guards; the pass's root-level groups fold
    /// the entries from `root_fold_watermark`.
    folds: Rc<BranchFolds>,
    root_fold_watermark: usize,
    pub(in crate::slot) removed_payload_count: usize,
    pub(in crate::slot) removed_node_count: usize,
    pub(in crate::slot) removed_group_count: usize,
    pub(crate) request_compaction: bool,
    pub(crate) request_anchor_storage_compaction: bool,
    pub(crate) request_payload_storage_compaction: bool,
    // Up to two spare states chain here in a single Cell on the thread state.
    pub(crate) next_spare: Option<Box<Self>>,
}

// The frames of a host whose state goes back to the spare states: a frame
// takes about 410 bytes on 32-bit targets.
const SHARED_STATE_FRAMES: usize = 64;

#[cfg(test)]
impl Default for SlotWriteSessionState {
    fn default() -> Self {
        Self::new(Rc::default())
    }
}

impl SlotWriteSessionState {
    pub(crate) fn new(folds: Rc<BranchFolds>) -> Self {
        Self {
            root: RootFrame::default(),
            group_stack: GroupFrameStack::default(),
            late_nodes: Vec::new(),
            has_pending_ancestor_spans: false,
            slow_begin_mask: 0,
            payload_location_refreshes: HashMap::default(),
            pending_finalize: None,
            folds,
            root_fold_watermark: 0,
            removed_payload_count: 0,
            removed_node_count: 0,
            removed_group_count: 0,
            request_compaction: false,
            request_anchor_storage_compaction: false,
            request_payload_storage_compaction: false,
            next_spare: None,
        }
    }

    // Whether a host gives the state back to its thread's spare states
    // after a pass: the state of a deep host, such as an app's root, holds
    // the frames of its depth and stays with that host.
    pub(crate) fn is_shared(&self) -> bool {
        self.group_stack.capacity() <= SHARED_STATE_FRAMES
    }

    /// Binds the composer's branch guards for the next pass, which
    /// [`Self::reset_for_pass`] then starts.
    pub(crate) fn set_folds(&mut self, folds: Rc<BranchFolds>) {
        self.folds = folds;
    }

    pub(in crate::slot) const COMPACT_PAYLOAD_THRESHOLD: usize = 16 * 1024;
    const COMPACT_NODE_THRESHOLD: usize = 16 * 1024;
    const COMPACT_GROUP_THRESHOLD: usize = 32 * 1024;

    pub(crate) fn reset_for_pass(&mut self, mode: SlotPassMode) {
        self.root.reset(matches!(mode, SlotPassMode::Compose));
        self.group_stack.clear();
        self.late_nodes.clear();
        self.has_pending_ancestor_spans = false;
        self.slow_begin_mask = 0;
        self.payload_location_refreshes.clear();
        if self.pending_finalize.is_some() {
            self.discard_pending_finalize_on_reset();
        }
        self.root_fold_watermark = self.folds.len();
        self.folds.watermark_moved();
        self.removed_payload_count = 0;
        self.removed_node_count = 0;
        self.removed_group_count = 0;
        self.request_compaction = false;
        self.request_anchor_storage_compaction = false;
        self.request_payload_storage_compaction = false;
    }

    pub(crate) fn removed_nothing(&self) -> bool {
        self.removed_payload_count == 0
            && self.removed_node_count == 0
            && self.removed_group_count == 0
    }

    pub(in crate::slot) fn note_removed_payloads(&mut self, count: usize) {
        self.removed_payload_count += count;
        self.update_compaction_hint();
    }

    const SLOW_PAYLOAD_REFRESH: u8 = 1;
    const SLOW_INSERT_RUN: u8 = 2;

    #[inline]
    pub(in crate::slot) fn needs_slow_begin_group(&self) -> bool {
        self.slow_begin_mask != 0
    }

    #[inline]
    pub(in crate::slot) fn note_insert_run(&mut self) {
        self.slow_begin_mask |= Self::SLOW_INSERT_RUN;
    }

    #[inline]
    pub(in crate::slot) fn has_insert_run(&self) -> bool {
        (self.slow_begin_mask & Self::SLOW_INSERT_RUN) != 0
    }

    #[inline]
    pub(crate) fn clear_insert_run(&mut self) {
        self.slow_begin_mask &= !Self::SLOW_INSERT_RUN;
    }

    pub(in crate::slot) fn note_payload_location_refresh(&mut self, owner: AnchorId, start: usize) {
        self.slow_begin_mask |= Self::SLOW_PAYLOAD_REFRESH;
        self.payload_location_refreshes
            .entry(owner)
            .and_modify(|current| *current = (*current).min(start))
            .or_insert(start);
    }

    pub(in crate::slot) fn has_pending_payload_location_refreshes(&self) -> bool {
        !self.payload_location_refreshes.is_empty()
    }

    #[cfg(any(test, debug_assertions))]
    pub(in crate::slot) fn pending_payload_location_refresh_count(&self) -> usize {
        self.payload_location_refreshes.len()
    }

    pub(crate) fn flush_payload_location_refreshes(&mut self, table: &mut SlotTable) {
        table.flush_payload_location_refreshes(self);
        #[cfg(any(test, debug_assertions))]
        self.debug_assert_no_pending_payload_location_refreshes("writer payload refresh flush");
    }

    #[cfg(test)]
    pub(in crate::slot) fn pending_payload_location_refresh_start(
        &self,
        owner: AnchorId,
    ) -> Option<usize> {
        self.payload_location_refreshes.get(&owner).copied()
    }

    #[cfg(any(test, debug_assertions))]
    pub(in crate::slot) fn debug_assert_no_pending_payload_location_refreshes(
        &self,
        operation: &'static str,
    ) {
        debug_assert!(
            !self.has_pending_payload_location_refreshes(),
            "payload location refreshes must be flushed after {operation}"
        );
    }

    pub(in crate::slot) fn drain_payload_location_refreshes(
        &mut self,
    ) -> impl Iterator<Item = (AnchorId, usize)> + '_ {
        self.slow_begin_mask &= !Self::SLOW_PAYLOAD_REFRESH;
        self.payload_location_refreshes.drain()
    }

    pub(in crate::slot) fn note_removed_nodes(&mut self, count: usize) {
        self.removed_node_count += count;
        self.update_compaction_hint();
    }

    pub(in crate::slot) fn note_detached_subtrees(&mut self, subtrees: &[DetachedSubtree]) {
        self.removed_group_count += subtrees
            .iter()
            .map(DetachedSubtree::group_count)
            .sum::<usize>();
        self.removed_payload_count += subtrees
            .iter()
            .map(DetachedSubtree::payload_count)
            .sum::<usize>();
        self.removed_node_count += subtrees
            .iter()
            .map(DetachedSubtree::node_count)
            .sum::<usize>();
        self.update_compaction_hint();
    }

    #[cold]
    #[inline(never)]
    fn discard_pending_finalize_on_reset(&mut self) {
        if let Some(pending) = self.pending_finalize.take() {
            if !pending.rejected_restore_subtrees.is_empty() {
                log::error!(
                    "slot writer reset discarded {} rejected restore subtrees that were not finalized",
                    pending.rejected_restore_subtrees.len()
                );
            }
            if !pending.pending_finalize_nodes.is_empty() {
                log::error!(
                    "slot writer reset discarded {} pending finalize nodes that were not finalized",
                    pending.pending_finalize_nodes.len()
                );
            }
        }
    }

    #[inline]
    pub(in crate::slot) fn has_pending_finalize_cleanup(&self) -> bool {
        self.pending_finalize.is_some()
    }

    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn queue_rejected_restore_subtree(&mut self, subtree: DetachedSubtree) {
        self.pending_finalize
            .get_or_insert_default()
            .rejected_restore_subtrees
            .push(PendingSubtreeDisposal::new(subtree));
    }

    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn drain_rejected_restore_subtrees(
        &mut self,
    ) -> Vec<PendingSubtreeDisposal> {
        let Some(pending) = self.pending_finalize.as_mut() else {
            return Vec::new();
        };
        let out = std::mem::take(&mut pending.rejected_restore_subtrees);
        if pending.pending_finalize_nodes.is_empty() {
            self.pending_finalize = None;
        }
        out
    }

    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn restore_rejected_restore_subtrees(
        &mut self,
        subtrees: impl IntoIterator<Item = PendingSubtreeDisposal>,
    ) {
        let mut iter = subtrees.into_iter().peekable();
        if iter.peek().is_some() {
            self.pending_finalize
                .get_or_insert_default()
                .rejected_restore_subtrees
                .extend(iter);
        }
    }

    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn restore_pending_finalize_nodes(
        &mut self,
        nodes: impl IntoIterator<Item = PendingNodeDisposal>,
    ) {
        let mut iter = nodes.into_iter().peekable();
        if iter.peek().is_some() {
            self.pending_finalize
                .get_or_insert_default()
                .pending_finalize_nodes
                .extend(iter);
        }
    }

    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn drain_pending_finalize_nodes(&mut self) -> Vec<PendingNodeDisposal> {
        let Some(pending) = self.pending_finalize.as_mut() else {
            return Vec::new();
        };
        let out = std::mem::take(&mut pending.pending_finalize_nodes);
        if pending.rejected_restore_subtrees.is_empty() {
            self.pending_finalize = None;
        }
        out
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn restore_pending_finalize(
        &mut self,
        subtrees: impl IntoIterator<Item = PendingSubtreeDisposal>,
        nodes: impl IntoIterator<Item = PendingNodeDisposal>,
    ) {
        self.restore_rejected_restore_subtrees(subtrees);
        self.restore_pending_finalize_nodes(nodes);
    }

    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn pending_ancestor_span_deltas(
        &self,
        table: &SlotTable,
    ) -> Vec<(AnchorId, u32, u32)> {
        if !self.has_pending_ancestor_spans {
            return Vec::new();
        }
        let mut deltas = Vec::new();
        let mut carry_groups: u32 = 0;
        let mut carry_nodes: u32 = 0;
        for depth in (0..self.group_stack.len()).rev() {
            let frame = &self.group_stack[depth];
            if (carry_groups | carry_nodes) != 0 {
                deltas.push((frame.group_anchor, carry_groups, carry_nodes));
            }
            carry_groups = carry_groups.saturating_add(frame.pending_ancestor_groups);
            carry_nodes = carry_nodes.saturating_add(frame.pending_ancestor_nodes);
        }
        if (carry_groups | carry_nodes) != 0
            && !self.group_stack.is_empty()
            && let Some(root_index) = table.open_group_index(
                self.group_stack[0].group_anchor,
                self.group_stack[0].group_index,
            )
        {
            let mut ancestor = table.groups[root_index].parent_anchor;
            while ancestor.is_valid() {
                deltas.push((ancestor, carry_groups, carry_nodes));
                let Some(idx) = table.active_group_index(ancestor) else {
                    break;
                };
                ancestor = table.groups[idx].parent_anchor;
            }
        }
        deltas
    }

    #[cold]
    #[inline(never)]
    pub(in crate::slot) fn pending_late_nodes_by_anchor(
        &self,
        table: &SlotTable,
    ) -> Vec<(AnchorId, &[NodeRecord])> {
        if self.late_nodes.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut end = self.late_nodes.len();
        for depth in (0..self.group_stack.len()).rev() {
            if end == 0 {
                break;
            }
            let frame = &self.group_stack[depth];
            let Some(group_index) = table.open_group_index(frame.group_anchor, frame.group_index)
            else {
                break;
            };
            let waiting = frame
                .node_cursor
                .saturating_sub(table.group_node_len_at(group_index))
                .min(end);
            if waiting > 0 {
                let start = end - waiting;
                out.push((frame.group_anchor, &self.late_nodes[start..end]));
                end = start;
            }
        }
        out
    }

    fn update_compaction_hint(&mut self) {
        let payload_pressure = self.removed_payload_count >= Self::COMPACT_PAYLOAD_THRESHOLD;
        let node_pressure = self.removed_node_count >= Self::COMPACT_NODE_THRESHOLD;
        let group_pressure = self.removed_group_count >= Self::COMPACT_GROUP_THRESHOLD;
        self.request_compaction |= payload_pressure || node_pressure || group_pressure;
        self.request_anchor_storage_compaction |= group_pressure;
        self.request_payload_storage_compaction |= payload_pressure;
    }

    fn fold_watermark(&self) -> usize {
        self.group_stack
            .last()
            .map_or(self.root_fold_watermark, |frame| frame.fold_watermark)
    }

    #[inline]
    pub(in crate::slot) fn branch_fold(&self) -> crate::Key {
        self.folds
            .cached_fold()
            .unwrap_or_else(|| self.folds.fold(self.fold_watermark()))
    }

    pub(in crate::slot) fn mix_branch_fold(&self, key: crate::Key) -> crate::Key {
        let fold = self.branch_fold();
        if fold == super::super::BRANCH_PATH_ROOT {
            return key;
        }
        mix_fold(fold, key)
    }

    pub(in crate::slot) fn current_parent_anchor(&self) -> AnchorId {
        self.group_stack
            .last()
            .map_or(AnchorId::INVALID, |frame| frame.group_anchor)
    }

    pub(in crate::slot) fn current_child_cursor(&self) -> usize {
        if let Some(frame) = self.group_stack.last() {
            frame.next_child_index
        } else {
            self.root.next_child_index
        }
    }

    pub(in crate::slot) fn advance_parent_after_child(&mut self, subtree_end: usize) {
        if let Some(parent) = self.group_stack.last_mut() {
            parent.next_child_index = subtree_end;
            parent.ended_children = parent.ended_children.saturating_add(1);
        } else {
            self.root.next_child_index = subtree_end;
        }
    }

    /// Moves the parent's child cursor back to `first_child`, the start of
    /// its children.
    pub(in crate::slot) fn restart_parent_children(&mut self, first_child: usize) {
        if let Some(parent) = self.group_stack.last_mut() {
            parent.next_child_index = first_child;
            parent.ended_children = 0;
        } else {
            self.root.next_child_index = first_child;
        }
    }

    pub(in crate::slot) fn push_group_frame(
        &mut self,
        anchor: AnchorId,
        group_index: usize,
        old_payload_len: usize,
        old_node_len: usize,
    ) {
        let fold_watermark = self.folds.begin_group();
        let frame = self.group_stack.push();
        frame.reset(anchor, group_index, old_payload_len, old_node_len);
        frame.fold_watermark = fold_watermark;
    }

    // Closes the top frame and returns its group's anchor, index, and any
    // deferred strict-ancestor group/node span deltas.
    pub(in crate::slot) fn pop_group_frame(&mut self) -> Option<(AnchorId, usize, u32, u32)> {
        let frame = self.group_stack.pop()?;
        let popped = (
            frame.group_anchor,
            frame.group_index,
            frame.pending_ancestor_groups,
            frame.pending_ancestor_nodes,
        );
        self.folds.watermark_moved_to(self.fold_watermark());
        Some(popped)
    }
}

#[cfg(test)]
#[path = "tests/state_tests.rs"]
mod tests;
