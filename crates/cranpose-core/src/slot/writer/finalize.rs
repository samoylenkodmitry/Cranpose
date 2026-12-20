use super::super::{
    DetachedSubtree, SlotWriteSession,
    detach::{dispose_detached_node_now, dispose_detached_subtree_now},
};
use crate::{Applier, NodeError};

impl SlotWriteSession<'_> {
    #[cold]
    #[inline(never)]
    fn finalize_insert_run(&mut self) {
        self.settle_insert_run();
        self.table.flush_stale_group_indexes();
    }

    #[cold]
    #[inline(never)]
    fn finalize_pending_cleanup(&mut self, applier: &mut dyn Applier) -> Result<(), NodeError> {
        let result = self.finalize_pending_cleanup_inner(applier);
        if result.is_err() {
            self.table.settle_pass_for_introspection(self.state);
        }
        result
    }

    fn dispose_rejected_subtrees_now(
        &mut self,
        applier: &mut dyn Applier,
    ) -> Result<(), NodeError> {
        let mut pending = self.state.drain_rejected_restore_subtrees().into_iter();
        while let Some(subtree) = pending.next() {
            if let Err(err) = dispose_detached_subtree_now(applier, &subtree) {
                self.state
                    .restore_rejected_restore_subtrees(std::iter::once(subtree).chain(pending));
                return Err(err);
            }
            self.table.invalidate_detached_subtree_anchors(&subtree);
            self.lifecycle.queue_subtree_disposal(subtree);
        }
        Ok(())
    }

    fn dispose_pending_nodes_now(&mut self, applier: &mut dyn Applier) -> Result<(), NodeError> {
        let mut pending = self.state.drain_pending_finalize_nodes().into_iter();
        while let Some((node_id, generation)) = pending.next() {
            if let Err(err) = dispose_detached_node_now(applier, node_id) {
                self.state.restore_pending_finalize_nodes(
                    std::iter::once((node_id, generation)).chain(pending),
                );
                return Err(err);
            }
        }
        Ok(())
    }

    fn finalize_pending_cleanup_inner(
        &mut self,
        applier: &mut dyn Applier,
    ) -> Result<(), NodeError> {
        self.dispose_rejected_subtrees_now(applier)?;
        self.dispose_pending_nodes_now(applier)?;
        while !self.state.group_stack.is_empty() {
            let result = self.finish_group_body();
            self.end_group();
            let mut subtrees = result.detached_children.into_iter();
            while let Some(subtree) = subtrees.next() {
                if let Err(err) = dispose_detached_subtree_now(applier, &subtree) {
                    self.state.restore_rejected_restore_subtrees(
                        std::iter::once(subtree).chain(subtrees),
                    );
                    self.state.restore_pending_finalize_nodes(
                        result
                            .direct_nodes
                            .into_iter()
                            .map(|id| (id, applier.node_generation(id))),
                    );
                    return Err(err);
                }
                self.table.invalidate_detached_subtree_anchors(&subtree);
                self.lifecycle.queue_subtree_disposal(subtree);
            }
            let mut nodes = result.direct_nodes.into_iter();
            while let Some(node_id) = nodes.next() {
                if let Err(err) = dispose_detached_node_now(applier, node_id) {
                    self.state.restore_pending_finalize_nodes(
                        std::iter::once(node_id)
                            .chain(nodes)
                            .map(|id| (id, applier.node_generation(id))),
                    );
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn finalize_pass(
        &mut self,
        applier: &mut dyn Applier,
    ) -> Result<Vec<DetachedSubtree>, NodeError> {
        if !self.state.group_stack.is_empty() || self.state.has_pending_finalize_cleanup() {
            self.finalize_pending_cleanup(applier)?;
        }
        self.table.flush_pending_ancestor_spans(self.state);
        self.flush_payload_location_refreshes();
        #[cfg(any(test, debug_assertions))]
        self.state
            .debug_assert_no_pending_payload_location_refreshes("finalize_pass");

        let root_detached = self.table.root_finish_result(self.state);
        if self.table.has_insert_run() {
            self.finalize_insert_run();
        } else {
            self.table.flush_stale_group_indexes();
        }
        self.state.note_detached_subtrees(&root_detached);
        #[cfg(any(test, debug_assertions))]
        self.state
            .debug_assert_valid_after(self.table, "finalize_pass");
        Ok(root_detached)
    }
}

impl super::super::SlotTable {
    #[cold]
    #[inline(never)]
    pub(crate) fn settle_pass_for_introspection(
        &mut self,
        state: &mut super::SlotWriteSessionState,
    ) {
        self.settle_insert_run();
        state.clear_insert_run();
        self.flush_stale_group_indexes();
        self.flush_pending_ancestor_spans(state);
        self.join_all_late_nodes(state);
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn settle_without_state(&mut self) {
        self.settle_insert_run();
        self.flush_stale_group_indexes();
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn abandon_pass(
        &mut self,
        state: &mut super::SlotWriteSessionState,
    ) -> (Vec<DetachedSubtree>, Vec<(crate::NodeId, u32)>) {
        self.settle_insert_run();
        state.clear_insert_run();
        self.flush_stale_group_indexes();
        self.flush_pending_ancestor_spans(state);
        self.join_all_late_nodes(state);
        state.flush_payload_location_refreshes(self);
        let subtrees = state.drain_rejected_restore_subtrees();
        let nodes = state.drain_pending_finalize_nodes();
        state.group_stack.clear();
        state.late_nodes.clear();
        (subtrees, nodes)
    }
}
