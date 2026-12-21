use super::{SlotsHost, SlotsHostInner};
use crate::{DisposalBatch, NodeError, SlotTable, composer, slot};

#[derive(Clone, Copy, Default)]
pub(super) struct IdentityCompaction {
    pub(super) anchors: bool,
    pub(super) payloads: bool,
}

impl IdentityCompaction {
    #[inline]
    pub(super) const fn any(self) -> bool {
        self.anchors || self.payloads
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.anchors |= other.anchors;
        self.payloads |= other.payloads;
    }
}

#[cold]
#[inline(never)]
pub(super) fn drop_host_with_parked_disposals(storage_key: usize, inner: &mut SlotsHostInner) {
    let parked = std::mem::take(&mut inner.parked_disposals);
    if let Some((applier_host, disposal)) = parked.into_teardown_disposal(
        Some((&mut inner.table, storage_key)),
        Some(&mut inner.lifecycle),
    ) && let Err(err) = applier_host.dispose_nodes(disposal)
    {
        log::error!("parked batch disposal failed while dropping SlotsHost {storage_key}: {err}");
    }
    if let Some(state) = inner.runtime_state.clone() {
        state.dispose_host_on_drop(storage_key, &mut inner.table, &mut inner.lifecycle);
    } else {
        inner.lifecycle.dispose_slot_table(&mut inner.table);
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SlotsHost {
    #[inline]
    pub(crate) fn has_parked_disposals(&self) -> bool {
        self.has_parked_disposals.get()
    }

    #[inline]
    pub(crate) fn has_deferred_compaction(&self) -> bool {
        self.has_deferred_compaction.get()
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn park_disposals(&self, batch: DisposalBatch) {
        if !batch.has_work() {
            return;
        }
        let mut inner = self.inner.borrow_mut();
        if inner.parked_disposals.has_work() {
            inner.parked_disposals.append_parked(batch);
        } else {
            inner.parked_disposals = batch;
        }
        self.has_parked_disposals.set(true);
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn take_parked_disposals(&self) -> Option<DisposalBatch> {
        if !self.has_parked_disposals.get() {
            return None;
        }
        let mut inner = self.inner.borrow_mut();
        self.has_parked_disposals.set(false);
        let parked = std::mem::take(&mut inner.parked_disposals);
        parked.has_work().then_some(parked)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn finish_disposed_subtrees_in_place(&self, subtrees: &mut [slot::DetachedSubtree]) {
        if subtrees.is_empty() {
            return;
        }
        {
            let mut inner = self.inner.borrow_mut();
            let SlotsHostInner {
                table, lifecycle, ..
            } = &mut *inner;
            for subtree in subtrees {
                table.invalidate_detached_subtree_anchors(subtree);
                lifecycle.queue_subtree_disposal_in_place(subtree);
            }
        }
        self.flush_pending_drops();
    }

    pub(crate) fn finish_deferred_compaction(&self) {
        if !self.has_deferred_compaction.get() || self.has_parked_disposals.get() {
            return;
        }
        self.finish_deferred_compaction_slow();
    }

    #[cold]
    #[inline(never)]
    fn finish_deferred_compaction_slow(&self) {
        let mut inner = self.inner.borrow_mut();
        let SlotsHostInner {
            table,
            runtime_state,
            parked_disposals,
            deferred_compaction,
            ..
        } = &mut *inner;
        if !deferred_compaction.any() || parked_disposals.has_work() {
            return;
        }
        let compaction = std::mem::take(deferred_compaction);
        self.has_deferred_compaction.set(false);
        self.compact_identity_storage_now(runtime_state.as_deref(), table, compaction);
    }

    #[cold]
    #[inline(never)]
    pub(super) fn dispose_parked_disposals_outside_pass(
        &self,
        operation: &'static str,
    ) -> Result<(), NodeError> {
        let pending_disposal = {
            let mut inner = self.inner.borrow_mut();
            let host_key = self.storage_key();
            let SlotsHostInner {
                table,
                lifecycle,
                active_pass,
                parked_disposals,
                ..
            } = &mut *inner;
            if active_pass.is_some() {
                return Err(NodeError::SlotHostUnavailable {
                    operation,
                    reason: "slot pass is active",
                });
            }
            if !parked_disposals.has_work() {
                self.has_parked_disposals.set(false);
                return Ok(());
            }
            let parked = std::mem::take(parked_disposals);
            self.has_parked_disposals.set(false);
            parked.into_teardown_disposal(Some((table, host_key)), Some(lifecycle))
        };
        if let Some((applier_host, disposal)) = pending_disposal {
            applier_host.dispose_nodes(disposal)?;
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    pub(super) fn compact_identity_storage_now(
        &self,
        runtime_state: Option<&composer::ComposerRuntimeState>,
        table: &mut SlotTable,
        compaction: IdentityCompaction,
    ) {
        if let Some(state) = runtime_state {
            state.compact_table_identity_storage_for_host(
                self,
                table,
                compaction.anchors,
                compaction.payloads,
            );
        } else {
            if compaction.anchors {
                table.compact_anchor_registry_storage(None);
            }
            if compaction.payloads {
                table.compact_payload_anchor_registry_storage(None);
            }
        }
    }
}
