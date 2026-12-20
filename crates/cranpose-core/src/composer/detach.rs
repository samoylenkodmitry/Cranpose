// Disposition of detached subtrees: retain reusable groups, split nested
// movables out of leaving groups, and dispose the rest.

use super::movable_owners::movable_hooks;
use crate::{
    ComposerCore, NodeError, NodeId, RecomposeScope, RetentionMode, ScopeId, SlotsHost,
    retention::RetainKey,
    slots_host::{PendingDetachedDisposition, PendingDetachedSubtree},
};

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl ComposerCore {
    pub(super) fn dispose_detached_nodes(&self, nodes: &[NodeId]) {
        if nodes.is_empty() {
            return;
        }
        let mut commands = self.commands.borrow_mut();
        for &id in nodes {
            commands.push_dispose_detached_node(id);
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
                    self.dispose_detached_subtree_in_host(slots_host, subtree)
                }
                RetentionMode::RetainWhenInactive => {
                    self.retain_detached_subtree_in_host(slots_host, parent_scope, subtree)
                }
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
        {
            let mut applier = self.applier.borrow_dyn();
            for item in &pending {
                for root in item.subtree.collect_checked_root_nodes("disposal") {
                    if let Err(err) = applier.get_mut(root) {
                        drop(applier);
                        slots_host.push_pending_detached_items(pending);
                        return Err(err);
                    }
                }
            }
        }
        let mut iter = pending.into_iter();
        while let Some(item) = iter.next() {
            let result = match item.disposition {
                PendingDetachedDisposition::Route => self.handle_detached_children_in_host(
                    slots_host,
                    item.parent_scope,
                    vec![item.subtree],
                ),
                PendingDetachedDisposition::Dispose => {
                    self.dispose_detached_subtree_in_host(slots_host, item.subtree)
                }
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
        let Some(root_key) = subtree.root_key_checked() else {
            log::error!("retention rejected detached subtree without a root group");
            return self.dispose_detached_subtree_in_host(slots_host, subtree);
        };
        let root_nodes = subtree.collect_checked_root_nodes("retention");
        let mut first_detach = None;
        let mut extra_detaches = Vec::new();
        {
            let mut applier = self.applier.borrow_dyn();
            for &root in &root_nodes {
                let node = match applier.get_mut(root) {
                    Ok(node) => node,
                    Err(err) => {
                        drop(applier);
                        slots_host.push_pending_detached_one(PendingDetachedSubtree::route(
                            parent_scope,
                            subtree,
                        ));
                        return Err(err);
                    }
                };
                if let Some(parent_id) = node.parent() {
                    if first_detach.is_none() {
                        first_detach = Some((parent_id, root));
                    } else {
                        extra_detaches.push((parent_id, root));
                    }
                }
            }
        }
        subtree.scopes().for_each(RecomposeScope::deactivate);
        if first_detach.is_some() {
            let mut commands = self.commands.borrow_mut();
            for (parent_id, child_id) in first_detach.into_iter().chain(extra_detaches) {
                commands.push_detach_child(parent_id, child_id);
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
        let root_nodes = subtree.collect_checked_root_nodes("disposal");
        {
            let mut applier = self.applier.borrow_dyn();
            for &root in &root_nodes {
                if let Err(err) = applier.get_mut(root) {
                    drop(applier);
                    slots_host.push_pending_detached_one(PendingDetachedSubtree::dispose(subtree));
                    return Err(err);
                }
            }
        }
        subtree.scopes().for_each(RecomposeScope::deactivate);
        self.dispose_detached_nodes(&root_nodes);
        slots_host.with_table_and_lifecycle_mut(|table, lifecycle| {
            table.invalidate_detached_subtree_anchors(&subtree);
            lifecycle.queue_subtree_disposal(subtree);
        });
        Ok(())
    }
}
