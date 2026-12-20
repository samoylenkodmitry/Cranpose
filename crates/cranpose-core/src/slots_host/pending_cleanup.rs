use std::rc::Rc;

use super::{SlotsHost, SlotsHostInner};
use crate::{
    Applier, ApplierHost, NodeDisposal, NodeError, RecomposeScope, ScopeId, SlotTable, composer,
    slot,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PendingDetachedDisposition {
    Route,
    Dispose,
}

pub(crate) struct PendingDetachedSubtree {
    pub(crate) parent_scope: Option<ScopeId>,
    pub(crate) subtree: slot::DetachedSubtree,
    pub(crate) disposition: PendingDetachedDisposition,
}

impl PendingDetachedSubtree {
    pub(crate) fn route(parent_scope: Option<ScopeId>, subtree: slot::DetachedSubtree) -> Self {
        Self {
            parent_scope,
            subtree,
            disposition: PendingDetachedDisposition::Route,
        }
    }

    pub(crate) fn dispose(subtree: slot::DetachedSubtree) -> Self {
        Self {
            parent_scope: None,
            subtree,
            disposition: PendingDetachedDisposition::Dispose,
        }
    }
}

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

#[derive(Default)]
pub(crate) struct PendingHostCleanup {
    pub(crate) detached: Vec<PendingDetachedSubtree>,
    pub(crate) pending_disposals: Vec<slot::DetachedSubtree>,
    pub(crate) head_disposal_roots: Option<Vec<slot::PendingNodeDisposal>>,
    pub(crate) pending_direct_nodes: Vec<slot::PendingNodeDisposal>,
    pub(crate) finalize_subtrees: Vec<slot::PendingSubtreeDisposal>,
    pub(crate) finalize_nodes: Vec<slot::PendingNodeDisposal>,
    pub(super) deferred_compaction: IdentityCompaction,
}

impl PendingHostCleanup {
    pub(crate) fn has_disposals(&self) -> bool {
        !self.pending_disposals.is_empty() || !self.pending_direct_nodes.is_empty()
    }

    pub(crate) fn has_pending_subtrees(&self) -> bool {
        !self.detached.is_empty()
            || !self.pending_disposals.is_empty()
            || !self.finalize_subtrees.is_empty()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.detached.is_empty()
            && self.pending_disposals.is_empty()
            && self.pending_direct_nodes.is_empty()
            && self.finalize_subtrees.is_empty()
            && self.finalize_nodes.is_empty()
            && !self.deferred_compaction.any()
    }

    fn drain_all_for_disposal(
        &mut self,
    ) -> (Vec<slot::DetachedSubtree>, Vec<slot::PendingNodeDisposal>) {
        let mut nodes = std::mem::take(&mut self.finalize_nodes);
        nodes.append(&mut self.pending_direct_nodes);
        let mut subtrees = Vec::with_capacity(
            self.finalize_subtrees.len() + self.pending_disposals.len() + self.detached.len(),
        );
        for entry in self.finalize_subtrees.drain(..) {
            entry.append_pending_roots(&mut nodes);
            subtrees.push(entry.into_subtree());
        }
        let head_roots = self.head_disposal_roots.take();
        for (idx, subtree) in self.pending_disposals.drain(..).enumerate() {
            if idx == 0
                && let Some(remaining) = &head_roots
            {
                nodes.extend(remaining.iter().rev().copied());
            } else {
                subtree.append_disposal_roots(&mut nodes);
            }
            subtrees.push(subtree);
        }
        for item in self.detached.drain(..) {
            item.subtree.append_disposal_roots(&mut nodes);
            subtrees.push(item.subtree);
        }
        self.deferred_compaction = IdentityCompaction::default();
        (subtrees, nodes)
    }

    pub(crate) fn abandon_into(
        &mut self,
        table: &mut SlotTable,
        lifecycle: &mut slot::SlotLifecycleCoordinator,
    ) {
        let (subtrees, _) = self.drain_all_for_disposal();
        for subtree in subtrees {
            subtree.scopes().for_each(RecomposeScope::deactivate);
            table.invalidate_detached_subtree_anchors(&subtree);
            lifecycle.queue_subtree_disposal(subtree);
        }
    }
}

#[cold]
#[inline(never)]
pub(super) fn restore_pending_finalize_into_state(
    pending_cleanup: &mut Option<Box<PendingHostCleanup>>,
    state: &mut slot::SlotWriteSessionState,
) -> bool {
    let Some(pending) = pending_cleanup.as_mut() else {
        return false;
    };
    if !pending.finalize_subtrees.is_empty() || !pending.finalize_nodes.is_empty() {
        state.restore_pending_finalize(
            pending.finalize_subtrees.drain(..),
            pending.finalize_nodes.drain(..),
        );
    }
    !pending.detached.is_empty()
}

#[cold]
#[inline(never)]
pub(super) fn prepare_pending_cleanup_disposal(
    runtime_state: Option<&composer::ComposerRuntimeState>,
    table: &mut SlotTable,
    lifecycle: &mut slot::SlotLifecycleCoordinator,
    pending: &mut PendingHostCleanup,
) -> Option<(Rc<dyn ApplierHost>, NodeDisposal)> {
    let (subtrees, nodes) = pending.drain_all_for_disposal();
    for subtree in &subtrees {
        subtree.scopes().for_each(RecomposeScope::deactivate);
        table.invalidate_detached_subtree_anchors(subtree);
    }
    let Some(applier_host) = runtime_state.and_then(composer::ComposerRuntimeState::applier_host)
    else {
        for subtree in subtrees {
            lifecycle.queue_subtree_disposal(subtree);
        }
        return None;
    };
    let mut disposal_lifecycle = slot::SlotLifecycleCoordinator::default();
    for subtree in subtrees {
        disposal_lifecycle.queue_subtree_disposal(subtree);
    }
    if nodes.is_empty() && disposal_lifecycle.pending_drops_len() == 0 {
        return None;
    }
    Some((
        applier_host,
        NodeDisposal::from_host_parts(nodes, disposal_lifecycle),
    ))
}

#[cold]
#[inline(never)]
pub(super) fn drop_host_with_pending_cleanup(storage_key: usize, inner: &mut SlotsHostInner) {
    if let Some(mut pending) = inner.pending_cleanup.take()
        && let Some((applier_host, disposal)) = prepare_pending_cleanup_disposal(
            inner.runtime_state.as_deref(),
            &mut inner.table,
            &mut inner.lifecycle,
            &mut pending,
        )
        && let Err(err) = applier_host.dispose_nodes(disposal)
    {
        log::error!(
            "pending subtree disposal failed while dropping SlotsHost {storage_key}: {err}"
        );
    }
    if let Some(state) = inner.runtime_state.clone() {
        state.dispose_host_on_drop(storage_key, &mut inner.table, &mut inner.lifecycle);
    } else {
        inner.lifecycle.dispose_slot_table(&mut inner.table);
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SlotsHost {
    #[cold]
    #[inline(never)]
    pub(crate) fn push_pending_detached_one(&self, item: PendingDetachedSubtree) {
        self.inner
            .borrow_mut()
            .pending_cleanup
            .get_or_insert_default()
            .detached
            .push(item);
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn push_pending_detached_items(&self, items: Vec<PendingDetachedSubtree>) {
        if !items.is_empty() {
            self.inner
                .borrow_mut()
                .pending_cleanup
                .get_or_insert_default()
                .detached
                .extend(items);
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn push_pending_detached_routes(
        &self,
        parent_scope: Option<ScopeId>,
        subtrees: Vec<slot::DetachedSubtree>,
    ) {
        if !subtrees.is_empty() {
            self.inner
                .borrow_mut()
                .pending_cleanup
                .get_or_insert_default()
                .detached
                .extend(
                    subtrees
                        .into_iter()
                        .map(|subtree| PendingDetachedSubtree::route(parent_scope, subtree)),
                );
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn push_pending_detached_disposes(&self, subtrees: Vec<slot::DetachedSubtree>) {
        if !subtrees.is_empty() {
            self.inner
                .borrow_mut()
                .pending_cleanup
                .get_or_insert_default()
                .detached
                .extend(subtrees.into_iter().map(PendingDetachedSubtree::dispose));
        }
    }

    pub(crate) fn has_pending_disposals(&self) -> bool {
        self.inner
            .borrow()
            .pending_cleanup
            .as_deref()
            .is_some_and(PendingHostCleanup::has_disposals)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn push_pending_disposal_subtree(&self, subtree: slot::DetachedSubtree) {
        self.inner
            .borrow_mut()
            .pending_cleanup
            .get_or_insert_default()
            .pending_disposals
            .push(subtree);
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn push_pending_direct_nodes(&self, nodes: Vec<slot::PendingNodeDisposal>) {
        if !nodes.is_empty() {
            self.inner
                .borrow_mut()
                .pending_cleanup
                .get_or_insert_default()
                .pending_direct_nodes
                .extend(nodes);
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn take_pending_detached(&self) -> Vec<PendingDetachedSubtree> {
        let mut inner = self.inner.borrow_mut();
        let Some(pending) = inner.pending_cleanup.as_mut() else {
            return Vec::new();
        };
        std::mem::take(&mut pending.detached)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn flush_pending_disposals_in_applier(
        &self,
        applier: &mut dyn Applier,
    ) -> Result<(), NodeError> {
        let (mut subtrees, mut head_roots, mut direct_nodes) = {
            let mut inner = self.inner.borrow_mut();
            let Some(pending) = inner.pending_cleanup.as_mut() else {
                return Ok(());
            };
            (
                std::mem::take(&mut pending.pending_disposals),
                pending.head_disposal_roots.take(),
                std::mem::take(&mut pending.pending_direct_nodes),
            )
        };
        for idx in 0..subtrees.len() {
            let step = if idx == 0
                && let Some(remaining) = head_roots.as_mut()
            {
                let res = slot::dispose_remaining_roots(remaining, applier);
                if res.is_ok() {
                    head_roots = None;
                }
                res
            } else {
                slot::dispose_fresh_subtree_roots(&subtrees[idx], applier, &mut head_roots)
            };
            if let Err(err) = step {
                let mut inner = self.inner.borrow_mut();
                let SlotsHostInner {
                    table,
                    lifecycle,
                    pending_cleanup,
                    ..
                } = &mut *inner;
                for subtree in subtrees.drain(..idx) {
                    table.invalidate_detached_subtree_anchors(&subtree);
                    lifecycle.queue_subtree_disposal(subtree);
                }
                let pending = pending_cleanup.get_or_insert_default();
                let tail = std::mem::take(&mut pending.pending_disposals);
                subtrees.extend(tail);
                pending.pending_disposals = subtrees;
                pending.head_disposal_roots = head_roots;
                let direct_tail = std::mem::take(&mut pending.pending_direct_nodes);
                direct_nodes.extend(direct_tail);
                pending.pending_direct_nodes = direct_nodes;
                return Err(err);
            }
        }
        if !subtrees.is_empty() {
            let mut inner = self.inner.borrow_mut();
            let SlotsHostInner {
                table,
                lifecycle,
                pending_cleanup,
                ..
            } = &mut *inner;
            for subtree in subtrees.drain(..) {
                table.invalidate_detached_subtree_anchors(&subtree);
                lifecycle.queue_subtree_disposal(subtree);
            }
            if let Some(pending) = pending_cleanup.as_mut()
                && pending.pending_disposals.is_empty()
            {
                pending.pending_disposals = subtrees;
            }
        }
        for idx in 0..direct_nodes.len() {
            if let Err(err) = slot::dispose_pending_node_now(applier, &mut direct_nodes[idx]) {
                let mut inner = self.inner.borrow_mut();
                let pending = inner.pending_cleanup.get_or_insert_default();
                let mut remaining = direct_nodes.split_off(idx);
                remaining.append(&mut pending.pending_direct_nodes);
                pending.pending_direct_nodes = remaining;
                return Err(err);
            }
        }
        if !direct_nodes.is_empty() {
            direct_nodes.clear();
            let mut inner = self.inner.borrow_mut();
            if let Some(pending) = inner.pending_cleanup.as_mut()
                && pending.pending_direct_nodes.is_empty()
            {
                pending.pending_direct_nodes = direct_nodes;
            }
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn finish_flushed_disposals(&self) {
        self.flush_pending_drops();
        let mut inner = self.inner.borrow_mut();
        let SlotsHostInner {
            table,
            runtime_state,
            pending_cleanup,
            ..
        } = &mut *inner;
        let Some(pending) = pending_cleanup.as_mut() else {
            return;
        };
        if pending.has_pending_subtrees() {
            return;
        }
        let compaction = std::mem::take(&mut pending.deferred_compaction);
        if !compaction.any() {
            return;
        }
        self.compact_identity_storage_now(runtime_state.as_deref(), table, compaction);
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
