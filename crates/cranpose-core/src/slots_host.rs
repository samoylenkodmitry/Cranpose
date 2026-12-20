use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    num::NonZeroUsize,
    rc::{Rc, Weak},
};

mod pending_cleanup;

use pending_cleanup::{
    IdentityCompaction, PendingHostCleanup, drop_host_with_pending_cleanup,
    prepare_pending_cleanup_disposal, restore_pending_finalize_into_state,
};
pub(crate) use pending_cleanup::{PendingDetachedDisposition, PendingDetachedSubtree};

use crate::{
    Applier, NodeError, RecomposeScope, ScopeId, SlotDebugSnapshot, SlotTable, SlotTableDebugStats,
    composer, slot,
};

/// Holds a slot table into which a composition writes: the main composition has one, and each
/// subcomposition has its own.
pub struct SlotsHost {
    storage_key: Cell<usize>,
    pub(crate) inner: RefCell<SlotsHostInner>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SlotPassOutcome(u8);

impl SlotPassOutcome {
    const COMPACTED: u8 = 1 << 0;
    const COMPACT_ANCHORS: u8 = 1 << 1;
    const COMPACT_PAYLOADS: u8 = 1 << 2;
    const TRIM_GROWTH_SLACK: u8 = 1 << 3;
    const HAS_PENDING_DISPOSALS: u8 = 1 << 4;

    #[inline]
    pub(crate) const fn compacted(self) -> bool {
        (self.0 & Self::COMPACTED) != 0
    }

    #[inline]
    pub(crate) const fn compact_anchor_registry_storage(self) -> bool {
        (self.0 & Self::COMPACT_ANCHORS) != 0
    }

    #[inline]
    pub(crate) const fn compact_payload_storage(self) -> bool {
        (self.0 & Self::COMPACT_PAYLOADS) != 0
    }

    #[inline]
    pub(crate) const fn trim_growth_slack(self) -> bool {
        (self.0 & Self::TRIM_GROWTH_SLACK) != 0
    }

    #[inline]
    pub(crate) const fn has_pending_disposals(self) -> bool {
        (self.0 & Self::HAS_PENDING_DISPOSALS) != 0
    }

    #[inline]
    pub(crate) fn set_has_pending_disposals(&mut self, value: bool) {
        if value {
            self.0 |= Self::HAS_PENDING_DISPOSALS;
        } else {
            self.0 &= !Self::HAS_PENDING_DISPOSALS;
        }
    }
}

#[derive(Default)]
pub(crate) struct FinishedSlotPass {
    pub(crate) outcome: SlotPassOutcome,
    pub(crate) detached_root_children: Vec<slot::DetachedSubtree>,
    pub(crate) has_pending_detached: bool,
}

pub(crate) struct SlotsHostInner {
    table: SlotTable,
    nested_hosts: Vec<Weak<SlotsHost>>,
    lifecycle: slot::SlotLifecycleCoordinator,
    runtime_state: Option<Rc<composer::ComposerRuntimeState>>,
    pub(crate) active_pass: Option<NonZeroUsize>,
    /// The writer state of the active pass. Between passes a deep host,
    /// such as an app's root, keeps its own; a shallow one's goes back to
    /// the thread's spare states when its pass finishes.
    pub(crate) pass_state: Option<Box<slot::SlotWriteSessionState>>,
    pub(crate) pending_cleanup: Option<Box<PendingHostCleanup>>,
}

impl SlotsHostInner {
    #[inline]
    pub(crate) fn write_session(&mut self) -> slot::SlotWriteSession<'_> {
        let Self {
            table,
            lifecycle,
            active_pass,
            pass_state,
            ..
        } = self;
        let state = pass_state
            .as_mut()
            .filter(|_| active_pass.is_some())
            .expect("slot write session requires an active pass");
        table.write_session(lifecycle, state)
    }
}

// A writer state for a pass under `folds`: one of the thread's spare states
// when it has one. Up to two spare states chain through `next_spare`.
fn spare_write_state(folds: &Rc<slot::BranchFolds>) -> Box<slot::SlotWriteSessionState> {
    match crate::thread_state::try_runtimes(|state| {
        let mut head = state.spare_write_states.take()?;
        state.spare_write_states.set(head.next_spare.take());
        Some(head)
    })
    .flatten()
    {
        Some(mut state) => {
            state.set_folds(Rc::clone(folds));
            state
        }
        None => Box::new(slot::SlotWriteSessionState::new(Rc::clone(folds))),
    }
}

fn recycle_write_state(mut state: Box<slot::SlotWriteSessionState>) {
    crate::thread_state::try_runtimes(|threads| {
        let head = threads.spare_write_states.take();
        if head.as_ref().is_none_or(|first| first.next_spare.is_none()) {
            state.next_spare = head;
            threads.spare_write_states.set(Some(state));
        } else {
            threads.spare_write_states.set(head);
        }
    });
}

impl Drop for SlotsHost {
    fn drop(&mut self) {
        let storage_key = self.storage_key.get();
        let inner = self.inner.get_mut();
        if inner.pending_cleanup.is_some() {
            drop_host_with_pending_cleanup(storage_key, inner);
            return;
        }
        if let Some(state) = inner.runtime_state.clone() {
            state.dispose_host_on_drop(storage_key, &mut inner.table, &mut inner.lifecycle);
        } else {
            inner.lifecycle.dispose_slot_table(&mut inner.table);
        }
    }
}

impl SlotsHost {
    /// Returns a key that identifies the slot table the host holds. It changes when the table is
    /// replaced or taken out.
    pub fn storage_key(&self) -> usize {
        self.storage_key.get()
    }

    /// Creates a host around the slot table `storage`.
    pub fn new(storage: SlotTable) -> Self {
        let storage_key = storage.storage_id();
        Self {
            storage_key: Cell::new(storage_key),
            inner: RefCell::new(SlotsHostInner {
                table: storage,
                nested_hosts: Vec::new(),
                lifecycle: slot::SlotLifecycleCoordinator::default(),
                runtime_state: None,
                active_pass: None,
                pass_state: None,
                pending_cleanup: None,
            }),
        }
    }

    /// Records `nested` as a host composed inside this one, so that forgetting effects here reaches
    /// it too. Does nothing while this host is in use.
    pub fn note_nested_host(&self, nested: &Rc<Self>) {
        let Ok(mut inner) = self.inner.try_borrow_mut() else {
            return;
        };
        inner.nested_hosts.retain(|held| held.upgrade().is_some());
        if inner
            .nested_hosts
            .iter()
            .any(|held| held.upgrade().is_some_and(|host| Rc::ptr_eq(&host, nested)))
        {
            return;
        }
        inner.nested_hosts.push(Rc::downgrade(nested));
    }

    pub(crate) fn forget_effects(&self) -> bool {
        let (forgotten, nested, runtime_state) = {
            let Ok(mut inner) = self.inner.try_borrow_mut() else {
                return false;
            };
            if inner.active_pass.is_some() {
                return false;
            }
            let drops = inner.table.take_effect_drops();
            inner.nested_hosts.retain(|held| held.upgrade().is_some());
            let nested: Vec<Rc<Self>> = inner
                .nested_hosts
                .iter()
                .filter_map(Weak::upgrade)
                .collect();
            (drops, nested, inner.runtime_state.clone())
        };
        let mut any = !forgotten.is_empty();
        drop(forgotten);
        for host in nested {
            any |= host.forget_effects();
        }
        if any {
            self.borrow()
                .scopes()
                .for_each(RecomposeScope::force_recompose);
            if let Some(runtime_state) = runtime_state {
                runtime_state.force_recompose_retained_scopes(self.storage_key());
            }
        }
        any
    }

    pub(crate) fn bind_runtime_state(&self, state: &Rc<composer::ComposerRuntimeState>) {
        let mut inner = self.inner.borrow_mut();
        inner.runtime_state = Some(Rc::clone(state));
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn rebind_orphaned_runtime_state(
        &self,
        state: &Rc<composer::ComposerRuntimeState>,
    ) -> bool {
        let inner = self.inner.borrow();
        if inner.active_pass.is_some() {
            log::error!("cannot rebind SlotsHost during an active pass");
            return false;
        }
        let Some(bound_state) = inner.runtime_state.as_ref() else {
            drop(inner);
            self.bind_runtime_state(state);
            return true;
        };
        if Rc::ptr_eq(bound_state, state) {
            return true;
        }
        if bound_state.has_live_applier_host() {
            return false;
        }
        drop(inner);

        self.flush_pending_drops();
        let mut lifecycle = {
            let mut inner = self.inner.borrow_mut();
            if inner.active_pass.is_some() {
                log::error!("cannot rebind SlotsHost during an active pass");
                return false;
            }
            let Some(bound_state) = inner.runtime_state.as_ref() else {
                inner.runtime_state = Some(Rc::clone(state));
                return true;
            };
            if Rc::ptr_eq(bound_state, state) {
                return true;
            }
            if bound_state.has_live_applier_host() {
                return false;
            }

            let previous_state = Rc::clone(bound_state);
            let host_key = self.storage_key();
            let SlotsHostInner {
                table,
                lifecycle,
                runtime_state,
                pending_cleanup,
                ..
            } = &mut *inner;
            if let Some(mut pending) = pending_cleanup.take() {
                pending.abandon_into(table, lifecycle);
            }
            previous_state.abandon_retained_subtrees_for_host(host_key, table, lifecycle);
            *runtime_state = Some(Rc::clone(state));
            std::mem::take(lifecycle)
        };
        lifecycle.flush_pending_drops();
        true
    }

    pub(crate) fn runtime_state(&self) -> Option<Rc<composer::ComposerRuntimeState>> {
        self.inner.borrow().runtime_state.clone()
    }

    pub(crate) fn runtime_state_ptr(&self) -> Option<*const composer::ComposerRuntimeState> {
        self.inner.borrow().runtime_state.as_ref().map(Rc::as_ptr)
    }

    pub(crate) fn borrow(&self) -> Ref<'_, SlotTable> {
        Ref::map(self.inner.borrow(), |inner| &inner.table)
    }

    pub(crate) fn borrow_mut(&self) -> RefMut<'_, SlotTable> {
        RefMut::map(self.inner.borrow_mut(), |inner| &mut inner.table)
    }

    /// Takes the slot table out of the host after disposing what it retained. Fails if other
    /// references to the host exist or a slot pass is active.
    pub fn into_table(self: Rc<Self>) -> Result<SlotTable, NodeError> {
        if Rc::strong_count(&self) != 1 {
            return Err(NodeError::SlotHostUnavailable {
                operation: "SlotsHost::into_table",
                reason: "other host references are alive",
            });
        }
        self.take_table_for_transfer()
    }

    fn take_table_for_transfer(&self) -> Result<SlotTable, NodeError> {
        self.take_table_detached("SlotsHost::into_table", composer::HostTableDisposal::Keep)
    }

    #[cold]
    #[inline(never)]
    fn dispose_pending_cleanup_outside_pass(
        &self,
        operation: &'static str,
    ) -> Result<(), NodeError> {
        let pending_disposal = {
            let mut inner = self.inner.borrow_mut();
            let SlotsHostInner {
                table,
                lifecycle,
                runtime_state,
                active_pass,
                pending_cleanup,
                ..
            } = &mut *inner;
            if active_pass.is_some() {
                return Err(NodeError::SlotHostUnavailable {
                    operation,
                    reason: "slot pass is active",
                });
            }
            let Some(mut pending) = pending_cleanup.take() else {
                return Ok(());
            };
            prepare_pending_cleanup_disposal(
                runtime_state.as_deref(),
                table,
                lifecycle,
                &mut pending,
            )
        };
        if let Some((applier_host, disposal)) = pending_disposal {
            applier_host.dispose_nodes(disposal)?;
        }
        Ok(())
    }

    fn take_table_detached(
        &self,
        operation: &'static str,
        table_disposal: composer::HostTableDisposal,
    ) -> Result<SlotTable, NodeError> {
        let _teardown = crate::runtime::enter_state_teardown_scope();
        if self.inner.borrow().active_pass.is_some() {
            return Err(NodeError::SlotHostUnavailable {
                operation,
                reason: "slot pass is active",
            });
        }
        self.dispose_pending_cleanup_outside_pass(operation)?;
        self.flush_pending_drops();
        let prepared = {
            let mut inner = self.inner.borrow_mut();
            if inner.active_pass.is_some() {
                return Err(NodeError::SlotHostUnavailable {
                    operation,
                    reason: "slot pass is active",
                });
            }
            let host_key = self.storage_key();
            let SlotsHostInner {
                table,
                lifecycle,
                runtime_state,
                ..
            } = &mut *inner;
            runtime_state.as_ref().and_then(|state| {
                state.prepare_retained_disposal_for_host(host_key, table, lifecycle, table_disposal)
            })
        };
        if let Some(prepared) = prepared {
            prepared.dispose()?;
        }
        let (taken, mut lifecycle) = {
            let mut inner = self.inner.borrow_mut();
            if inner.active_pass.is_some() {
                return Err(NodeError::SlotHostUnavailable {
                    operation,
                    reason: "slot pass is active",
                });
            }
            let SlotsHostInner {
                table,
                lifecycle,
                runtime_state,
                ..
            } = &mut *inner;
            if let Some(state) = runtime_state.take() {
                state.clear_host(self, table);
            }
            let taken = std::mem::take(table);
            self.storage_key.set(table.storage_id());
            (taken, std::mem::take(lifecycle))
        };
        lifecycle.flush_pending_drops();
        Ok(taken)
    }

    /// Disposes the content of the slot table and replaces it with an empty one. Fails while a slot
    /// pass is active.
    pub fn reset(&self) -> Result<(), NodeError> {
        let _teardown = crate::runtime::enter_state_teardown_scope();
        let mut old_table = self.take_table_detached(
            "SlotsHost::reset",
            composer::HostTableDisposal::DisposeWithRetained,
        )?;
        slot::SlotLifecycleCoordinator::default().dispose_slot_table(&mut old_table);
        Ok(())
    }

    pub(crate) fn abandon_after_apply_failure(&self) {
        let _teardown = crate::runtime::enter_state_teardown_scope();
        let inner = self.inner.borrow();
        if inner.active_pass.is_some() {
            log::error!("cannot abandon SlotsHost during an active pass");
            return;
        }
        let runtime_state = inner.runtime_state.clone();
        drop(inner);
        let mut inner = self.inner.borrow_mut();
        let mut lifecycle = std::mem::take(&mut inner.lifecycle);
        if let Some(mut pending_cleanup) = inner.pending_cleanup.take() {
            pending_cleanup.abandon_into(&mut inner.table, &mut lifecycle);
        }
        if let Some(state) = runtime_state {
            let host_key = self.storage_key();
            state.abandon_retained_subtrees_for_host(host_key, &mut inner.table, &mut lifecycle);
        }
        let mut old_table = std::mem::take(&mut inner.table);
        self.storage_key.set(inner.table.storage_id());
        inner.runtime_state = None;
        inner.lifecycle = slot::SlotLifecycleCoordinator::default();
        drop(inner);
        lifecycle.dispose_slot_table(&mut old_table);
    }

    #[cold]
    #[inline(never)]
    fn settle_for_introspection(&self) {
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            let SlotsHostInner {
                table,
                active_pass,
                pass_state,
                ..
            } = &mut *inner;
            if active_pass.is_some() {
                if let Some(state) = pass_state.as_mut() {
                    table.settle_pass_for_introspection(state);
                } else {
                    table.settle_without_state();
                }
            }
        }
    }

    pub(crate) fn debug_stats(&self) -> SlotTableDebugStats {
        self.settle_for_introspection();
        let inner = self.inner.borrow();
        let pending = inner.active_pass.and_then(|_| inner.pass_state.as_deref());
        let local = inner.table.debug_stats_with_pending(pending);
        let lifecycle = inner.lifecycle.debug_stats();
        let retention = inner
            .runtime_state
            .clone()
            .map_or_default(|state| state.slot_retention_debug_stats(self));
        SlotTableDebugStats::from_parts(local, lifecycle, retention)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn debug_snapshot(&self) -> SlotDebugSnapshot {
        self.settle_for_introspection();
        let inner = self.inner.borrow();
        let pending = inner.active_pass.and_then(|_| inner.pass_state.as_deref());
        let mut snapshot = inner.table.debug_snapshot_with_pending(pending);
        if let Some(state) = inner.runtime_state.clone() {
            state.fill_slot_debug_snapshot(self, &mut snapshot);
        }
        snapshot
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn debug_dump_slot_entries(&self) -> Vec<crate::SlotDebugEntry> {
        self.settle_for_introspection();
        let inner = self.inner.borrow();
        let pending = inner.active_pass.and_then(|_| inner.pass_state.as_deref());
        inner.table.debug_dump_slot_entries_with_pending(pending)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn debug_dump_groups(&self) -> Vec<(usize, crate::Key, Option<ScopeId>, usize)> {
        self.settle_for_introspection();
        let inner = self.inner.borrow();
        let pending = inner.active_pass.and_then(|_| inner.pass_state.as_deref());
        inner.table.debug_dump_groups_with_pending(pending)
    }

    pub(crate) fn begin_pass(&self, mode: slot::SlotPassMode, folds: &Rc<slot::BranchFolds>) {
        let mut inner = self.inner.borrow_mut();
        let SlotsHostInner {
            table,
            active_pass,
            pass_state,
            ..
        } = &mut *inner;
        if active_pass.is_some() {
            log::error!("slot pass already active for host");
            return;
        }
        let state = match pass_state {
            Some(state) => {
                state.set_folds(Rc::clone(folds));
                state
            }
            None => pass_state.insert(spare_write_state(folds)),
        };
        state.reset_for_pass(mode);
        *active_pass = Some(
            NonZeroUsize::new(table.storage_capacity().saturating_add(1))
                .unwrap_or(NonZeroUsize::MIN),
        );
    }

    pub(crate) fn has_active_pass(&self) -> bool {
        self.inner.borrow().active_pass.is_some()
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn abandon_active_pass(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.active_pass = None;
        let SlotsHostInner {
            table,
            pass_state,
            pending_cleanup,
            ..
        } = &mut *inner;
        if let Some(state) = pass_state.as_mut() {
            let (subtrees, nodes) = table.abandon_pass(state);
            if !subtrees.is_empty() || !nodes.is_empty() {
                let pending = pending_cleanup.get_or_insert_default();
                pending.finalize_subtrees.extend(subtrees);
                pending.finalize_nodes.extend(nodes);
            }
        } else {
            table.settle_without_state();
        }
    }

    pub(crate) fn borrow_inner_mut(&self) -> RefMut<'_, SlotsHostInner> {
        self.inner.borrow_mut()
    }

    pub(crate) fn with_write_session<R>(
        &self,
        f: impl FnOnce(&mut slot::SlotWriteSession<'_>) -> R,
    ) -> R {
        let mut inner = self.inner.borrow_mut();
        let mut session = inner.write_session();
        f(&mut session)
    }

    pub(crate) fn with_table_and_lifecycle_mut<R>(
        &self,
        f: impl FnOnce(&mut SlotTable, &mut slot::SlotLifecycleCoordinator) -> R,
    ) -> R {
        let mut inner = self.inner.borrow_mut();
        let SlotsHostInner {
            table, lifecycle, ..
        } = &mut *inner;
        f(table, lifecycle)
    }

    pub(crate) fn finish_pass(
        &self,
        applier: &mut dyn Applier,
    ) -> Result<FinishedSlotPass, NodeError> {
        let mut inner = self.inner.borrow_mut();
        let SlotsHostInner {
            table,
            lifecycle,
            active_pass,
            pass_state,
            pending_cleanup,
            ..
        } = &mut *inner;
        let (Some(storage_capacity), Some(state)) = (*active_pass, pass_state.as_mut()) else {
            return Ok(FinishedSlotPass::default());
        };

        state.flush_payload_location_refreshes(table);

        #[cfg(any(test, debug_assertions))]
        {
            table.write_session(lifecycle, state).settle_insert_run();
            if let Err(err) = state.validate(table) {
                log::error!("slot writer invariant violation before finalize_pass: {err:?}");
                return Err(NodeError::SlotHostUnavailable {
                    operation: "SlotsHost::finish_pass",
                    reason: "slot writer invariant violation",
                });
            }
        }

        let has_pending_detached = if pending_cleanup.is_some() {
            restore_pending_finalize_into_state(pending_cleanup, state)
        } else {
            false
        };

        let detached_root_children = {
            let mut session = table.write_session(lifecycle, state);
            session.finalize_pass(applier)?
        };

        *active_pass = None;
        let mut flags = 0_u8;
        if state.request_compaction {
            flags |= SlotPassOutcome::COMPACTED;
        }
        if state.request_anchor_storage_compaction {
            flags |= SlotPassOutcome::COMPACT_ANCHORS;
        }
        if state.request_payload_storage_compaction {
            flags |= SlotPassOutcome::COMPACT_PAYLOADS;
        }
        if state.removed_nothing() && table.storage_capacity() > storage_capacity.get() - 1 {
            flags |= SlotPassOutcome::TRIM_GROWTH_SLACK;
        }
        let outcome = SlotPassOutcome(flags);
        if state.is_shared()
            && let Some(state) = pass_state.take()
        {
            recycle_write_state(state);
        }
        Ok(FinishedSlotPass {
            outcome,
            detached_root_children,
            has_pending_detached,
        })
    }

    pub(crate) fn flush_pending_drops(&self) {
        if self.inner.borrow().lifecycle.pending_drops_len() == 0 {
            return;
        }
        self.flush_pending_drops_slow();
    }

    #[cold]
    #[inline(never)]
    fn flush_pending_drops_slow(&self) {
        loop {
            let item = self.inner.borrow_mut().lifecycle.pop_pending_drop();
            let Some(item) = item else { break };
            item.dispose();
        }
    }

    pub(crate) fn complete_pass_cleanup(&self, outcome: &mut SlotPassOutcome) {
        let mut inner = self.inner.borrow_mut();
        let SlotsHostInner {
            table,
            lifecycle,
            runtime_state,
            pending_cleanup,
            ..
        } = &mut *inner;
        debug_assert_eq!(
            lifecycle.pending_drops_len(),
            0,
            "pending drops must be flushed before pass cleanup"
        );
        if outcome.compacted() {
            table.compact_storage();
            lifecycle.compact_storage();
            if pending_cleanup
                .as_deref()
                .is_some_and(PendingHostCleanup::is_empty)
            {
                *pending_cleanup = None;
            }
        } else if outcome.trim_growth_slack() {
            table.trim_growth_slack();
        }
        let compaction = IdentityCompaction {
            anchors: outcome.compact_anchor_registry_storage(),
            payloads: outcome.compact_payload_storage(),
        };
        if compaction.any() {
            if pending_cleanup
                .as_deref()
                .is_some_and(PendingHostCleanup::has_pending_subtrees)
            {
                if let Some(pending) = pending_cleanup.as_mut() {
                    pending.deferred_compaction.merge(compaction);
                }
            } else {
                self.compact_identity_storage_now(runtime_state.as_deref(), table, compaction);
            }
        }
        outcome.set_has_pending_disposals(
            pending_cleanup
                .as_deref()
                .is_some_and(PendingHostCleanup::has_disposals),
        );
        table.assert_fast_integrity("slot pass cleanup");
        #[cfg(any(test, debug_assertions))]
        {
            table.debug_verify();
            if let Some(state) = runtime_state.clone() {
                state.debug_verify_host(self, table);
            }
        }
    }
}
