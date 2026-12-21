use std::rc::{Rc, Weak};

use super::disposal_batch::{
    BatchSubtreeMark, DisposalBatch, DisposalBatchInner, DisposeSubtreeChunk, StagedRetainEntry,
};
use crate::{
    Applier, ApplierHost, NodeDisposal, NodeError, SlotTable, SlotsHost,
    slot::{
        DetachedSubtree, PendingNodeDisposal, SlotLifecycleCoordinator, dispose_pending_node_now,
    },
};

pub(crate) enum TeardownAnchorTarget<'a> {
    Table(&'a mut SlotTable, usize),
    Host(&'a SlotsHost),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PreflightMode {
    FirstAttempt,
    Retry,
}

impl PreflightMode {
    #[inline]
    pub(super) const fn from_retry(retry: bool) -> Self {
        if retry {
            Self::Retry
        } else {
            Self::FirstAttempt
        }
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl DisposalBatch {
    // Preflights entries starting at `start` for an infallible measure pass.
    // Keeps the validated prefix in `self` and returns any blocked suffix as a
    // parked batch along with the error.
    #[cold]
    #[inline(never)]
    pub(crate) fn preflight_infallible_tail(
        &mut self,
        applier_host: &Rc<dyn ApplierHost>,
        start: BatchSubtreeMark,
    ) -> Option<(Self, NodeError)> {
        let inner = self.inner.as_mut()?;
        let mut applier = applier_host.borrow_dyn();
        for idx in start.retained..inner.retained.len() {
            let entry = &mut inner.retained[idx];
            if entry.preflighted {
                continue;
            }
            match preflight_subtree(
                &mut *applier,
                &entry.subtree,
                "retained detach",
                PreflightMode::from_retry(entry.retry),
            ) {
                Ok(()) => entry.preflighted = true,
                Err(err) => {
                    let blocked_retained = split_tail_for_retry(&mut inner.retained, idx);
                    let blocked_chunks =
                        split_chunks_for_retry(&mut inner.dispose_chunks, start.dispose_chunks);
                    return Some((
                        Self::from_blocked_parts(applier_host, blocked_retained, blocked_chunks),
                        err,
                    ));
                }
            }
        }
        for idx in start.dispose_chunks..inner.dispose_chunks.len() {
            let chunk = &mut inner.dispose_chunks[idx];
            if chunk.preflighted {
                continue;
            }
            match preflight_dispose_chunk_at(&mut *applier, chunk) {
                Ok(()) => chunk.preflighted = true,
                Err((failed_sub_idx, err)) => {
                    let blocked_chunks =
                        split_chunk_at_subtree(&mut inner.dispose_chunks, idx, failed_sub_idx);
                    return Some((
                        Self::from_blocked_parts(applier_host, Vec::new(), blocked_chunks),
                        err,
                    ));
                }
            }
        }
        None
    }

    fn from_blocked_parts(
        applier_host: &Rc<dyn ApplierHost>,
        retained: Vec<StagedRetainEntry>,
        dispose_chunks: Vec<DisposeSubtreeChunk>,
    ) -> Self {
        Self {
            inner: Some(Box::new(DisposalBatchInner {
                applier: Some(Rc::downgrade(applier_host)),
                retained,
                dispose_chunks,
                ..DisposalBatchInner::default()
            })),
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn into_teardown_disposal(
        mut self,
        fallback_table: Option<TeardownAnchorTarget<'_>>,
        fallback_lifecycle: Option<&mut SlotLifecycleCoordinator>,
    ) -> Option<(Rc<dyn ApplierHost>, NodeDisposal)> {
        let inner = self.inner.take()?;
        if !inner.has_work() {
            return None;
        }
        let Some(applier_host) = inner.applier.as_ref().and_then(Weak::upgrade) else {
            let dead = Self { inner: Some(inner) };
            dead.release_resources_without_applier_into(fallback_table, fallback_lifecycle);
            return None;
        };
        let mut nodes = inner.direct_nodes;
        let mut disposal_lifecycle = SlotLifecycleCoordinator::default();
        let mut fallback_table = fallback_table;
        for mut entry in inner.retained {
            entry
                .subtree
                .scopes()
                .for_each(crate::RecomposeScope::deactivate);
            entry.subtree.append_disposal_roots(&mut nodes);
            invalidate_subtree_anchors(
                &entry.source_host,
                entry.source_storage_key,
                &entry.subtree,
                &mut fallback_table,
            );
            disposal_lifecycle.queue_subtree_disposal_in_place(&mut entry.subtree);
        }
        for mut chunk in inner.dispose_chunks {
            chunk.append_teardown_roots(&mut nodes);
            for subtree in &mut chunk.subtrees[chunk.first_pending_idx..] {
                subtree.scopes().for_each(crate::RecomposeScope::deactivate);
                invalidate_subtree_anchors(
                    &chunk.source_host,
                    chunk.source_storage_key,
                    subtree,
                    &mut fallback_table,
                );
                disposal_lifecycle.queue_subtree_disposal_in_place(subtree);
            }
        }
        for cleanup in inner.cleanup.into_pending() {
            nodes.push(PendingNodeDisposal::new(
                cleanup.child_id,
                cleanup.generation,
            ));
        }
        if nodes.is_empty()
            && disposal_lifecycle.pending_drops_len() == 0
            && inner.slot_hosts.is_empty()
        {
            return None;
        }
        Some((
            applier_host,
            NodeDisposal::from_parts(nodes, disposal_lifecycle, inner.slot_hosts),
        ))
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn abandon_for_host(
        self,
        host: &SlotsHost,
        lifecycle: &mut SlotLifecycleCoordinator,
    ) -> Vec<Rc<SlotsHost>> {
        self.drain_without_applier(Some(TeardownAnchorTarget::Host(host)), lifecycle)
    }

    pub(super) fn release_resources_without_applier(
        self,
        fallback_table: Option<TeardownAnchorTarget<'_>>,
    ) {
        self.release_resources_without_applier_into(fallback_table, None);
    }

    fn drain_without_applier(
        mut self,
        mut fallback_table: Option<TeardownAnchorTarget<'_>>,
        lifecycle: &mut SlotLifecycleCoordinator,
    ) -> Vec<Rc<SlotsHost>> {
        let Some(inner) = self.inner.take() else {
            return Vec::new();
        };
        for mut entry in inner.retained {
            entry
                .subtree
                .scopes()
                .for_each(crate::RecomposeScope::deactivate);
            invalidate_subtree_anchors(
                &entry.source_host,
                entry.source_storage_key,
                &entry.subtree,
                &mut fallback_table,
            );
            lifecycle.queue_subtree_disposal_in_place(&mut entry.subtree);
        }
        for mut chunk in inner.dispose_chunks {
            for subtree in &mut chunk.subtrees[chunk.first_pending_idx..] {
                subtree.scopes().for_each(crate::RecomposeScope::deactivate);
                invalidate_subtree_anchors(
                    &chunk.source_host,
                    chunk.source_storage_key,
                    subtree,
                    &mut fallback_table,
                );
                lifecycle.queue_subtree_disposal_in_place(subtree);
            }
        }
        inner.slot_hosts
    }

    fn release_resources_without_applier_into(
        self,
        fallback_table: Option<TeardownAnchorTarget<'_>>,
        fallback_lifecycle: Option<&mut SlotLifecycleCoordinator>,
    ) {
        let slot_hosts = if let Some(lifecycle) = fallback_lifecycle {
            self.drain_without_applier(fallback_table, lifecycle)
        } else {
            let mut local_lifecycle = SlotLifecycleCoordinator::default();
            let slot_hosts = self.drain_without_applier(fallback_table, &mut local_lifecycle);
            local_lifecycle.flush_pending_drops();
            slot_hosts
        };
        drop(slot_hosts);
    }

    pub(crate) fn dispose_on_drop(self) {
        if !self.has_work() {
            return;
        }
        let _teardown = crate::runtime::enter_state_teardown_scope();
        if let Some((applier_host, disposal)) = self.into_teardown_disposal(None, None)
            && let Err(err) = applier_host.dispose_nodes(disposal)
        {
            log::error!("pending batch disposal failed on composer drop: {err}");
        }
    }
}

fn split_tail_for_retry(
    entries: &mut Vec<StagedRetainEntry>,
    start: usize,
) -> Vec<StagedRetainEntry> {
    if start >= entries.len() {
        return Vec::new();
    }
    let mut blocked = entries.split_off(start);
    for pending in &mut blocked {
        pending.retry = true;
        pending.preflighted = false;
    }
    blocked
}

fn split_chunks_for_retry(
    chunks: &mut Vec<DisposeSubtreeChunk>,
    start: usize,
) -> Vec<DisposeSubtreeChunk> {
    if start >= chunks.len() {
        return Vec::new();
    }
    let mut blocked = chunks.split_off(start);
    for pending in &mut blocked {
        pending.retry = true;
        pending.preflighted = false;
    }
    blocked
}

fn split_chunk_at_subtree(
    chunks: &mut Vec<DisposeSubtreeChunk>,
    chunk_idx: usize,
    failed_sub_idx: usize,
) -> Vec<DisposeSubtreeChunk> {
    if failed_sub_idx <= chunks[chunk_idx].first_pending_idx {
        return split_chunks_for_retry(chunks, chunk_idx);
    }
    let remaining_after = chunks.len().saturating_sub(chunk_idx + 1);
    let chunk = &mut chunks[chunk_idx];
    let blocked_subtrees = chunk.subtrees.split_off(failed_sub_idx);
    chunk.preflighted = true;
    let mut blocked = Vec::with_capacity(1 + remaining_after);
    blocked.push(DisposeSubtreeChunk {
        source_host: Weak::clone(&chunk.source_host),
        source_storage_key: chunk.source_storage_key,
        subtrees: blocked_subtrees,
        first_pending_idx: 0,
        remaining_roots: None,
        retry: true,
        preflighted: false,
    });
    blocked.extend(split_chunks_for_retry(chunks, chunk_idx + 1));
    blocked
}

fn invalidate_subtree_anchors(
    source_host: &Weak<SlotsHost>,
    source_storage_key: usize,
    subtree: &DetachedSubtree,
    fallback_table: &mut Option<TeardownAnchorTarget<'_>>,
) {
    match fallback_table.as_mut() {
        Some(TeardownAnchorTarget::Table(table, key)) if *key == source_storage_key => {
            table.invalidate_detached_subtree_anchors(subtree);
            return;
        }
        Some(TeardownAnchorTarget::Host(host)) if host.storage_key() == source_storage_key => {
            if let Ok(mut table) = host.try_borrow_mut() {
                table.invalidate_detached_subtree_anchors(subtree);
            }
            return;
        }
        _ => {}
    }
    if let Some(host) = source_host
        .upgrade()
        .filter(|host| host.storage_key() == source_storage_key)
        && let Ok(mut table) = host.try_borrow_mut()
    {
        table.invalidate_detached_subtree_anchors(subtree);
    }
}

pub(super) fn preflight_subtree(
    applier: &mut dyn Applier,
    subtree: &DetachedSubtree,
    operation: &'static str,
    mode: PreflightMode,
) -> Result<(), NodeError> {
    if subtree.node_count() == 0 {
        return Ok(());
    }
    let is_retry = mode == PreflightMode::Retry;
    subtree.try_for_each_checked_disposal_root(operation, |root| {
        if applier.node_generation(root.id) != root.generation
            && (is_retry || applier.get_ref(root.id).is_ok())
        {
            return Ok(());
        }
        applier.get_mut(root.id)?;
        Ok(())
    })
}

fn preflight_dispose_chunk_at(
    applier: &mut dyn Applier,
    chunk: &DisposeSubtreeChunk,
) -> Result<(), (usize, NodeError)> {
    let mode = PreflightMode::from_retry(chunk.retry);
    for (offset, subtree) in chunk.subtrees[chunk.first_pending_idx..].iter().enumerate() {
        if offset == 0 && chunk.remaining_roots.is_some() {
            continue;
        }
        if let Err(err) = preflight_subtree(applier, subtree, "disposal", mode) {
            return Err((chunk.first_pending_idx + offset, err));
        }
    }
    Ok(())
}

pub(super) fn preflight_dispose_chunk(
    applier: &mut dyn Applier,
    chunk: &DisposeSubtreeChunk,
) -> Result<(), NodeError> {
    preflight_dispose_chunk_at(applier, chunk).map_err(|(_, err)| err)
}

pub(super) fn execute_direct_nodes(
    applier: &mut dyn Applier,
    nodes: &mut Vec<PendingNodeDisposal>,
) -> Result<(), NodeError> {
    for idx in 0..nodes.len() {
        if let Err(err) = dispose_pending_node_now(applier, &mut nodes[idx]) {
            let remaining = nodes.split_off(idx);
            *nodes = remaining;
            return Err(err);
        }
    }
    nodes.clear();
    Ok(())
}
