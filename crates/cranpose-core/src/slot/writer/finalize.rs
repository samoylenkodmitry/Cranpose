use super::super::{
    DetachedSubtree, PendingNodeDisposal, SlotLifecycleCoordinator, SlotWriteSession,
};

#[derive(Default)]
pub(crate) struct FinalizedPassLeftovers {
    pub(crate) dispose_subtrees: Vec<DetachedSubtree>,
    pub(crate) direct_nodes: Vec<PendingNodeDisposal>,
}

#[derive(Default)]
pub(crate) struct FinalizedSlotPass {
    pub(crate) root_detached: Vec<DetachedSubtree>,
    pub(crate) leftovers: Option<Box<FinalizedPassLeftovers>>,
}

impl SlotWriteSession<'_> {
    #[cold]
    #[inline(never)]
    fn finalize_insert_run(&mut self) {
        self.settle_insert_run();
        self.table.flush_stale_group_indexes();
    }

    #[cold]
    #[inline(never)]
    fn collect_rejected_and_open_frame_leftovers(
        &mut self,
        dispose_subtrees: &mut Vec<DetachedSubtree>,
        direct_nodes: &mut Vec<PendingNodeDisposal>,
    ) {
        dispose_subtrees.extend(self.state.drain_rejected_restore_subtrees());
        while !self.state.group_stack.is_empty() {
            let result = self.finish_group_body();
            self.end_group();
            dispose_subtrees.extend(result.detached_children);
            direct_nodes.extend(result.direct_nodes);
        }
    }

    #[cold]
    #[inline(never)]
    fn collect_leftovers_boxed(&mut self) -> Option<Box<FinalizedPassLeftovers>> {
        let mut leftovers = FinalizedPassLeftovers::default();
        self.collect_rejected_and_open_frame_leftovers(
            &mut leftovers.dispose_subtrees,
            &mut leftovers.direct_nodes,
        );
        if leftovers.dispose_subtrees.is_empty() && leftovers.direct_nodes.is_empty() {
            None
        } else {
            Some(Box::new(leftovers))
        }
    }

    pub(crate) fn finalize_pass(&mut self) -> FinalizedSlotPass {
        let leftovers =
            if !self.state.group_stack.is_empty() || self.state.has_rejected_restore_subtrees() {
                self.collect_leftovers_boxed()
            } else {
                None
            };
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
        FinalizedSlotPass {
            root_detached,
            leftovers,
        }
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
        lifecycle: &mut SlotLifecycleCoordinator,
        state: &mut super::SlotWriteSessionState,
    ) -> (Vec<DetachedSubtree>, Vec<PendingNodeDisposal>) {
        let mut dispose_subtrees = Vec::new();
        let mut direct_nodes = Vec::new();
        if !state.group_stack.is_empty() || state.has_rejected_restore_subtrees() {
            let mut session = self.write_session(lifecycle, state);
            session.collect_rejected_and_open_frame_leftovers(
                &mut dispose_subtrees,
                &mut direct_nodes,
            );
        }
        self.settle_insert_run();
        state.clear_insert_run();
        self.flush_stale_group_indexes();
        self.flush_pending_ancestor_spans(state);
        self.join_all_late_nodes(state);
        state.flush_payload_location_refreshes(self);
        state.group_stack.clear();
        state.late_nodes.clear();
        (dispose_subtrees, direct_nodes)
    }
}
