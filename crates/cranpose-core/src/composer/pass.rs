// Slot-host pass lifecycle, batch commit, and threshold command flushing.

use std::rc::Rc;

use super::{Composer, ComposerCore, bind_slots_host_to_runtime_state};
use crate::{
    ApplyBatchContext, ApplyingCommands, BatchSubtreeMark, NodeError, RuntimeHandle, SlotsHost,
    slots_host::{PassCompactionMode, SlotPassOutcome},
    subcompose::SubcomposeDisposal,
};

pub(super) struct SlotHostPassGuard {
    core: Rc<ComposerCore>,
    pub(super) host: Rc<SlotsHost>,
    // The branch fold depth the pass began at.
    fold_base: usize,
    previous_moved_depth: u32,
}

impl SlotHostPassGuard {
    #[cold]
    #[inline(never)]
    fn abandon_active_pass(&self) {
        let (subtrees, nodes) = self.host.abandon_active_pass();
        self.core.capture_dispose_subtrees(&self.host, subtrees);
        self.core.capture_direct_nodes(nodes);
    }

    #[inline(never)]
    fn close(&mut self) {
        if self.host.has_active_pass() {
            self.abandon_active_pass();
        }
        match self.core.slot_hosts.pop() {
            Some(host) if Rc::ptr_eq(&host, &self.host) => {}
            Some(_) => {
                log::error!("slot host stack mismatch while closing slot host pass");
            }
            None => {
                log::error!("slot host stack underflow while closing slot host pass");
            }
        }
        self.core.branch_folds.end_pass(self.fold_base);
        self.core
            .branch_folds
            .set_moved_depth(self.previous_moved_depth);
        self.core.shared_state.movable_owners.leave_pass_depth();
    }
}

impl Drop for SlotHostPassGuard {
    fn drop(&mut self) {
        self.close();
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl Composer {
    #[cold]
    #[inline(never)]
    pub(crate) fn latch_error(&self, err: NodeError) {
        self.core.has_latched_error.set(true);
        self.commands_mut().disposals.latch_error(err);
    }

    #[inline]
    pub(crate) fn take_latched_error(&self) -> Option<NodeError> {
        if !self.core.has_latched_error.get() {
            return None;
        }
        self.take_latched_error_slow()
    }

    #[cold]
    #[inline(never)]
    fn take_latched_error_slow(&self) -> Option<NodeError> {
        self.core.has_latched_error.set(false);
        self.commands_mut().disposals.take_latched_error()
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn park_disposals_after_error(&self, host: &SlotsHost) {
        let mut commands = self.commands_mut();
        commands.clear_structural_commands();
        commands.disposals.mark_retry_and_clear_updates();
        if commands.disposals.has_work() {
            commands.disposals.bind_applier(&self.core.applier);
        }
        let parked = std::mem::take(&mut commands.disposals);
        drop(commands);
        host.park_disposals(parked);
    }

    #[inline]
    pub(crate) fn apply_batch_for_host(
        &self,
        host: &Rc<SlotsHost>,
        outside_runtime: Option<&RuntimeHandle>,
    ) -> Result<(), NodeError> {
        if let Some(err) = self.take_latched_error() {
            self.park_disposals_after_error(host);
            return Err(err);
        }
        // No composer is current here, so no node queues a command.
        let mut commands = self.core.commands.borrow_mut();
        commands.apply_batch(&ApplyBatchContext {
            applier_host: &self.core.applier,
            shared_state: &self.core.shared_state,
            root_host: host,
            outside_runtime,
        })
    }

    pub(crate) fn try_with_slot_host_pass<R>(
        &self,
        slots: &Rc<SlotsHost>,
        mode: crate::slot::SlotPassMode,
        f: impl FnOnce(&Self) -> R,
    ) -> Result<(R, SlotPassOutcome), NodeError> {
        let guard = self.begin_slot_host_pass(slots, mode);
        let result = f(self);
        let outcome = self.finish_slot_host_pass_at(&guard.host, BatchSubtreeMark::start())?;
        drop(guard);
        if let Some(err) = self.take_latched_error() {
            self.park_disposals_after_error(slots);
            slots.abandon_after_apply_failure();
            return Err(err);
        }
        Ok((result, outcome))
    }

    pub(crate) fn with_slot_host_pass<R>(
        &self,
        slots: Rc<SlotsHost>,
        mode: crate::slot::SlotPassMode,
        f: impl FnOnce(&Self) -> R,
    ) -> (R, SlotPassOutcome) {
        let preflight_start = self.core.commands.borrow().subtree_mark();
        let guard = self.begin_slot_host_pass(&slots, mode);
        let result = f(self);
        let outcome = match self.finish_slot_host_pass_at(&guard.host, preflight_start) {
            Ok(outcome) => outcome,
            Err(err) => {
                log::error!("slot host pass finalization failed: {err}");
                SlotPassOutcome::default()
            }
        };
        if self
            .core
            .commands
            .borrow()
            .queued()
            .is_some_and(|queue| queue.disposals.has_subtrees_past(preflight_start))
        {
            self.preflight_infallible_pass_tail(&guard.host, preflight_start);
        }
        drop(guard);
        (result, outcome)
    }

    #[cold]
    #[inline(never)]
    fn preflight_infallible_pass_tail(&self, host: &SlotsHost, preflight_start: BatchSubtreeMark) {
        let blocked = self
            .commands_mut()
            .disposals
            .preflight_infallible_tail(&self.core.applier, preflight_start);
        if let Some((parked, err)) = blocked {
            log::error!("measure slot pass disposal preflight deferred: {err}");
            host.park_disposals(parked);
        }
    }

    #[inline(never)]
    pub(super) fn begin_slot_host_pass(
        &self,
        slots: &Rc<SlotsHost>,
        mode: crate::slot::SlotPassMode,
    ) -> SlotHostPassGuard {
        let slots = bind_slots_host_to_runtime_state(&self.core.shared_state, slots);
        self.core.shared_state.movable_owners.enter_pass_depth();
        let fold_base = self.core.branch_folds.len();
        let previous_moved_depth = self.core.branch_folds.replace_moved_depth(0);
        slots.begin_pass(mode, &self.core.branch_folds);
        self.core.slot_hosts.push(Rc::clone(&slots));
        SlotHostPassGuard {
            core: self.clone_core(),
            host: slots,
            fold_base,
            previous_moved_depth,
        }
    }

    pub(super) fn finish_slot_host_pass(
        &self,
        slots: &Rc<SlotsHost>,
    ) -> Result<SlotPassOutcome, NodeError> {
        self.finish_slot_host_pass_at(slots, BatchSubtreeMark::start())
    }

    #[cold]
    #[inline(never)]
    fn resume_parked_disposals(
        &self,
        slots: &SlotsHost,
        parked_insert_at: BatchSubtreeMark,
    ) -> Result<(), NodeError> {
        if let Some(parked) = slots.take_parked_disposals() {
            self.commands_mut().disposals.insert_parked_at(
                parked_insert_at,
                parked,
                &self.core.applier,
            )?;
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn capture_finished_pass_detached(
        &self,
        slots: &Rc<SlotsHost>,
        root_detached: Vec<crate::slot::DetachedSubtree>,
        leftovers: Option<Box<crate::slot::FinalizedPassLeftovers>>,
    ) {
        if let Some(leftovers) = leftovers {
            self.core
                .capture_dispose_subtrees(slots, leftovers.dispose_subtrees);
            self.core.capture_direct_nodes(leftovers.direct_nodes);
        }
        if !root_detached.is_empty() {
            self.core
                .capture_detached_children(slots, None, root_detached);
        }
    }

    fn finish_slot_host_pass_at(
        &self,
        slots: &Rc<SlotsHost>,
        parked_insert_at: BatchSubtreeMark,
    ) -> Result<SlotPassOutcome, NodeError> {
        if slots.has_parked_disposals() {
            self.resume_parked_disposals(slots, parked_insert_at)?;
        }
        let finished = slots.finish_pass()?;
        if !finished.root_detached.is_empty() || finished.leftovers.is_some() {
            self.capture_finished_pass_detached(slots, finished.root_detached, finished.leftovers);
        }
        self.settle_pass_movables(slots);
        if self.core.shared_state.retains_or_stages_any() {
            self.commands_mut()
                .disposals
                .note_advance_retention_host(&self.core.applier, slots);
        }
        let compaction_mode = if finished.outcome.needs_identity_compaction()
            && self
                .core
                .commands
                .borrow()
                .queued()
                .is_some_and(|queue| queue.disposals.has_subtrees_for_host(slots.storage_key()))
        {
            PassCompactionMode::Defer
        } else {
            PassCompactionMode::Immediate
        };
        slots.complete_pass_cleanup(finished.outcome, compaction_mode);
        Ok(finished.outcome)
    }

    /// Detaches and disposes subcomposition roots evicted from their reuse pool.
    /// Applies pending composition commands before releasing the roots and their descendants.
    ///
    /// ```no_run
    /// # use cranpose_core::{Composer, NodeError, SubcomposeState};
    /// # fn finish(composer: &Composer, state: &mut SubcomposeState) -> Result<(), NodeError> {
    /// let evicted = state.finish_pass();
    /// composer.dispose_subcomposed_nodes(evicted)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn dispose_subcomposed_nodes(&self, disposal: SubcomposeDisposal) -> Result<(), NodeError> {
        if disposal.nodes.is_empty() && disposal.slot_hosts.is_empty() {
            return Ok(());
        }
        self.commands_mut()
            .disposals
            .push_subcompose_disposal(&self.core.applier, disposal);
        self.apply_pending_commands()
    }

    /// Disposes what a measure-time subcomposition dropped from `applier`, as
    /// [`Self::dispose_subcomposed_nodes`] does under a composer, for a pass
    /// [`Self::subcompose_measure_slot`] ran.
    #[inline]
    pub fn dispose_measure_subcomposed_nodes<A: crate::Applier + 'static>(
        applier: &crate::ApplierHandle<A>,
        disposal: SubcomposeDisposal,
    ) -> Result<(), NodeError> {
        if disposal.nodes.is_empty() && disposal.slot_hosts.is_empty() {
            return Ok(());
        }
        super::detach::dispose_subcomposed_nodes(applier.host_ref(), disposal)
    }

    #[inline]
    pub(crate) fn maybe_flush_large_commands(&self) {
        if self.core.flush_due.get() {
            self.flush_pending_commands_large_and_latch();
        }
    }

    #[cold]
    #[inline(never)]
    fn flush_pending_commands_large_and_latch(&self) {
        self.core.flush_due.set(false);
        if let Err(err) = self.flush_pending_commands_large() {
            log::error!("mid-composition command flush failed: {err}");
            self.latch_error(err);
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn flush_pending_commands_large(&self) -> Result<(), NodeError> {
        if self.core.has_latched_error.get() {
            return Ok(());
        }
        let mut applier = self.borrow_applier();
        // Outside the borrow: a node may queue a command when one reaches it.
        ApplyingCommands::of(&self.core.commands)
            .commands
            .queue_mut()
            .apply_command_prefix(&mut *applier)
    }
}
