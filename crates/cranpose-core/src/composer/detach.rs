// Disposition of detached subtrees: retain reusable groups, split nested
// movables out of leaving groups, and dispose the rest.

use super::{ComposerRuntimeState, movable_owners::movable_hooks};
use crate::{
    ApplierHost, ComposerCore, NodeError, RecomposeScope, RetentionMode, ScopeId, SlotsHost,
    retention::RetainKey,
    slots_host::{PendingDetachedDisposition, PendingDetachedSubtree},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DetachAttempt {
    Fresh,
    Retry,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostDisposalFlush {
    Skip,
    FlushHost,
}

impl HostDisposalFlush {
    pub(crate) const fn from_pending(has_pending: bool) -> Self {
        if has_pending {
            Self::FlushHost
        } else {
            Self::Skip
        }
    }
}

#[cold]
#[inline(never)]
pub(crate) fn flush_pending_host_disposals(
    applier_host: &dyn ApplierHost,
    shared_state: &ComposerRuntimeState,
    slots: &SlotsHost,
    host_flush: HostDisposalFlush,
) -> Result<(), NodeError> {
    let flush_host = host_flush == HostDisposalFlush::FlushHost;
    let mut flushed_extra = Vec::new();
    let result = {
        let mut applier = applier_host.borrow_dyn();
        let mut res = if flush_host {
            slots.flush_pending_disposals_in_applier(&mut *applier)
        } else {
            Ok(())
        };
        if res.is_ok() && shared_state.has_pending_disposal_hosts() {
            let flushed = shared_state.flush_pending_disposal_hosts(&mut *applier);
            flushed_extra = flushed.hosts;
            if let Some(err) = flushed.error {
                res = Err(err);
            }
        }
        res
    };
    if flush_host {
        slots.finish_flushed_disposals();
    }
    for extra in flushed_extra {
        extra.finish_flushed_disposals();
    }
    result
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl ComposerCore {
    pub(super) fn dispose_direct_nodes_in_host(
        &self,
        slots_host: &SlotsHost,
        nodes: Vec<crate::slot::PendingNodeDisposal>,
    ) {
        if !nodes.is_empty() {
            slots_host.push_pending_direct_nodes(nodes);
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn finish_root_detached_in_host(
        &self,
        slots_host: &SlotsHost,
        detached: Vec<crate::slot::DetachedSubtree>,
    ) -> Result<(), NodeError> {
        if let Err(err) = self.retry_pending_detached_in_host(slots_host) {
            slots_host.push_pending_detached_routes(None, detached);
            return Err(err);
        }
        if !detached.is_empty() {
            self.handle_detached_children_in_host(slots_host, None, detached)?;
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    pub(super) fn handle_detached_children_in_host(
        &self,
        slots_host: &SlotsHost,
        parent_scope: Option<ScopeId>,
        detached: Vec<crate::slot::DetachedSubtree>,
    ) -> Result<(), NodeError> {
        self.handle_detached_children_with_attempt(
            slots_host,
            parent_scope,
            detached,
            DetachAttempt::Fresh,
        )
    }

    fn handle_detached_children_with_attempt(
        &self,
        slots_host: &SlotsHost,
        parent_scope: Option<ScopeId>,
        detached: Vec<crate::slot::DetachedSubtree>,
        attempt: DetachAttempt,
    ) -> Result<(), NodeError> {
        let hooks = movable_hooks();
        let mut iter = detached.into_iter();
        while let Some(mut subtree) = iter.next() {
            let retention_mode = subtree
                .root_scope()
                .map_or_default(RecomposeScope::retention_mode);
            if let Some(hooks) = hooks {
                match (hooks.split_detached_child_movables)(
                    self,
                    slots_host,
                    &mut subtree,
                    retention_mode,
                ) {
                    Ok(true) => {
                        if let Err(err) = (hooks.handle_detached_movable)(self, slots_host, subtree)
                        {
                            slots_host.push_pending_detached_routes(parent_scope, iter.collect());
                            return Err(err);
                        }
                        continue;
                    }
                    Ok(false) => {}
                    Err(err) => {
                        slots_host.push_pending_detached_one(PendingDetachedSubtree::route(
                            parent_scope,
                            subtree,
                        ));
                        slots_host.push_pending_detached_routes(parent_scope, iter.collect());
                        return Err(err);
                    }
                }
            }
            let result = match retention_mode {
                RetentionMode::DisposeWhenInactive => {
                    self.dispose_detached_subtree_with_attempt(slots_host, subtree, attempt)
                }
                RetentionMode::RetainWhenInactive => self.retain_detached_subtree_with_attempt(
                    slots_host,
                    parent_scope,
                    subtree,
                    attempt,
                ),
            };
            if let Err(err) = result {
                slots_host.push_pending_detached_routes(parent_scope, iter.collect());
                return Err(err);
            }
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    pub(super) fn retry_pending_detached_in_host(
        &self,
        slots_host: &SlotsHost,
    ) -> Result<(), NodeError> {
        let pending = slots_host.take_pending_detached();
        if pending.is_empty() {
            return Ok(());
        }
        let mut iter = pending.into_iter();
        while let Some(item) = iter.next() {
            let result = match item.disposition {
                PendingDetachedDisposition::Route => self.handle_detached_children_with_attempt(
                    slots_host,
                    item.parent_scope,
                    vec![item.subtree],
                    DetachAttempt::Retry,
                ),
                PendingDetachedDisposition::Dispose => self.dispose_detached_subtree_with_attempt(
                    slots_host,
                    item.subtree,
                    DetachAttempt::Retry,
                ),
            };
            if let Err(err) = result {
                slots_host.push_pending_detached_items(iter.collect());
                return Err(err);
            }
        }
        Ok(())
    }

    pub(super) fn retain_detached_subtree_in_host(
        &self,
        slots_host: &SlotsHost,
        parent_scope: Option<ScopeId>,
        subtree: crate::slot::DetachedSubtree,
    ) -> Result<(), NodeError> {
        self.retain_detached_subtree_with_attempt(
            slots_host,
            parent_scope,
            subtree,
            DetachAttempt::Fresh,
        )
    }

    fn retain_detached_subtree_with_attempt(
        &self,
        slots_host: &SlotsHost,
        parent_scope: Option<ScopeId>,
        subtree: crate::slot::DetachedSubtree,
        attempt: DetachAttempt,
    ) -> Result<(), NodeError> {
        let Some(root_key) = subtree.root_key_checked() else {
            log::error!("retention rejected detached subtree without a root group");
            return self.dispose_detached_subtree_with_attempt(slots_host, subtree, attempt);
        };
        let mut first_detach = None;
        let mut extra_detaches = Vec::new();
        if subtree.node_count() != 0 {
            let check = {
                let mut applier = self.applier.borrow_dyn();
                subtree.try_for_each_checked_disposal_root("retention", |root| {
                    if applier.node_generation(root.id) != root.generation
                        && (attempt == DetachAttempt::Retry || applier.get_ref(root.id).is_ok())
                    {
                        return Ok(());
                    }
                    let node = applier.get_mut(root.id)?;
                    if let Some(parent_id) = node.parent() {
                        let detach = (parent_id, root.id, root.generation);
                        if first_detach.is_none() {
                            first_detach = Some(detach);
                        } else {
                            extra_detaches.push(detach);
                        }
                    }
                    Ok(())
                })
            };
            if let Err(err) = check {
                slots_host.push_pending_detached_one(PendingDetachedSubtree::route(
                    parent_scope,
                    subtree,
                ));
                return Err(err);
            }
        }
        subtree.scopes().for_each(RecomposeScope::deactivate);
        if first_detach.is_some() {
            let mut commands = self.commands.borrow_mut();
            for (parent_id, child_id, child_generation) in
                first_detach.into_iter().chain(extra_detaches)
            {
                commands.push_detach_child_checked(parent_id, child_id, child_generation);
            }
        }
        let pin = if root_key.is_movable() {
            crate::retention::RetentionPin::Pinned
        } else {
            crate::retention::RetentionPin::Unpinned
        };
        let evicted = self.shared_state.insert_retained(
            slots_host,
            RetainKey::for_group(parent_scope, root_key),
            subtree,
            pin,
        );
        self.dispose_evicted_subtrees(slots_host, evicted)
    }

    pub(super) fn evict_retained_subtrees_for_host(
        &self,
        slots_host: &SlotsHost,
    ) -> Result<(), NodeError> {
        if !self.shared_state.retains_any() {
            return Ok(());
        }
        let evicted = self.shared_state.advance_retention_pass(slots_host);
        self.dispose_evicted_subtrees(slots_host, evicted)
    }

    fn dispose_evicted_subtrees(
        &self,
        slots_host: &SlotsHost,
        evicted: Vec<crate::slot::DetachedSubtree>,
    ) -> Result<(), NodeError> {
        let mut iter = evicted.into_iter();
        while let Some(subtree) = iter.next() {
            if let Err(err) = self.dispose_detached_subtree_in_host(slots_host, subtree) {
                slots_host.push_pending_detached_disposes(iter.collect());
                return Err(err);
            }
        }
        Ok(())
    }

    pub(super) fn dispose_detached_subtree_in_host(
        &self,
        slots_host: &SlotsHost,
        subtree: crate::slot::DetachedSubtree,
    ) -> Result<(), NodeError> {
        self.dispose_detached_subtree_with_attempt(slots_host, subtree, DetachAttempt::Fresh)
    }

    fn dispose_detached_subtree_with_attempt(
        &self,
        slots_host: &SlotsHost,
        subtree: crate::slot::DetachedSubtree,
        attempt: DetachAttempt,
    ) -> Result<(), NodeError> {
        if subtree.node_count() == 0 {
            subtree.scopes().for_each(RecomposeScope::deactivate);
            slots_host.with_table_and_lifecycle_mut(|table, lifecycle| {
                table.invalidate_detached_subtree_anchors(&subtree);
                lifecycle.queue_subtree_disposal(subtree);
            });
            return Ok(());
        }
        let check = {
            let mut applier = self.applier.borrow_dyn();
            subtree.try_for_each_checked_disposal_root("disposal", |root| {
                if applier.node_generation(root.id) != root.generation
                    && (attempt == DetachAttempt::Retry || applier.get_ref(root.id).is_ok())
                {
                    return Ok(());
                }
                applier.get_mut(root.id)?;
                Ok(())
            })
        };
        if let Err(err) = check {
            slots_host.push_pending_detached_one(PendingDetachedSubtree::dispose(subtree));
            return Err(err);
        }
        subtree.scopes().for_each(RecomposeScope::deactivate);
        slots_host.push_pending_disposal_subtree(subtree);
        Ok(())
    }
}

pub(super) fn dispose_subcomposed_nodes(
    applier: &dyn ApplierHost,
    disposal: crate::subcompose::SubcomposeDisposal,
) -> Result<(), NodeError> {
    if disposal.nodes.is_empty() && disposal.slot_hosts.is_empty() {
        return Ok(());
    }
    let disposal = crate::NodeDisposal::from_subcomposed(disposal, &*applier.borrow_dyn());
    applier.dispose_nodes(disposal)
}
