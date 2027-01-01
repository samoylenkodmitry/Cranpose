use std::rc::Rc;

use smallvec::SmallVec;

use super::{
    CommandQueue,
    disposal_batch::{
        DisposalBatchInner, DisposeSubtreeChunk, MAX_SPARE_BATCH_ENTRIES, StagedRetainEntry,
        same_weak_applier_host,
    },
    disposal_teardown::{
        PreflightMode, execute_direct_nodes, preflight_dispose_chunk, preflight_subtree,
    },
};
use crate::{
    Applier, ApplierHost, NodeError, RuntimeHandle, SlotsHost,
    composer::ComposerRuntimeState,
    detach_child_from_parent,
    slot::{SlotLifecycleCoordinator, dispose_fresh_subtree_roots, dispose_remaining_roots},
};

pub(crate) struct ApplyBatchContext<'a> {
    pub(crate) applier_host: &'a Rc<dyn ApplierHost>,
    pub(crate) shared_state: &'a ComposerRuntimeState,
    pub(crate) root_host: &'a SlotsHost,
    pub(crate) outside_runtime: Option<&'a RuntimeHandle>,
}

impl ApplyBatchContext<'_> {
    #[inline]
    pub(crate) fn has_outside_updates(&self) -> bool {
        self.outside_runtime
            .is_some_and(RuntimeHandle::has_node_updates)
    }
}

fn preflight_all_retained(
    applier: &mut dyn Applier,
    entries: &mut [StagedRetainEntry],
) -> Result<(), NodeError> {
    for entry in entries.iter_mut() {
        if entry.preflighted {
            continue;
        }
        preflight_subtree(
            applier,
            &entry.subtree,
            "retained detach",
            PreflightMode::from_retry(entry.retry),
        )?;
        entry.preflighted = true;
    }
    Ok(())
}

fn preflight_all_chunks(
    applier: &mut dyn Applier,
    chunks: &mut [DisposeSubtreeChunk],
) -> Result<(), NodeError> {
    for chunk in chunks.iter_mut() {
        if chunk.preflighted {
            continue;
        }
        preflight_dispose_chunk(applier, chunk)?;
        chunk.preflighted = true;
    }
    Ok(())
}

fn preserve_retained_roots(batch: &mut DisposalBatchInner) {
    let DisposalBatchInner {
        retained, cleanup, ..
    } = batch;
    for entry in retained.iter() {
        if entry.subtree.node_count() == 0 {
            continue;
        }
        entry
            .subtree
            .for_each_disposal_root(|root| cleanup.preserve(root.id, root.generation));
    }
}

fn detach_retained_entry(
    applier: &mut dyn Applier,
    entry: &StagedRetainEntry,
) -> Result<(), NodeError> {
    if entry.subtree.node_count() == 0 {
        return Ok(());
    }
    entry
        .subtree
        .try_for_each_checked_disposal_root("retained detach", |root| {
            if applier.node_generation(root.id) != root.generation {
                return Ok(());
            }
            let parent_id = match applier.get_mut(root.id) {
                Ok(node) => node.parent(),
                Err(NodeError::Missing { .. }) => return Ok(()),
                Err(err) => return Err(err),
            };
            if let Some(parent_id) = parent_id {
                detach_child_from_parent(applier, parent_id, root.id)?;
            }
            Ok(())
        })
}

fn apply_retained_and_evictions(
    applier: &mut dyn Applier,
    shared_state: &ComposerRuntimeState,
    batch: &mut DisposalBatchInner,
) -> Result<(), NodeError> {
    let DisposalBatchInner {
        retained,
        dispose_chunks,
        advance_retention_hosts,
        spare_chunk_buf,
        ..
    } = batch;
    let mut failed: Option<(NodeError, Vec<StagedRetainEntry>)> = None;
    {
        let mut iter = retained.drain(..);
        while let Some(entry) = iter.next() {
            if let Err(err) = detach_retained_entry(applier, &entry) {
                let mut rest = Vec::with_capacity(1 + iter.len());
                rest.push(entry);
                rest.extend(iter);
                failed = Some((err, rest));
                break;
            }
            let live_host = entry.live_matching_host();
            let StagedRetainEntry {
                source_host,
                source_storage_key,
                subtree,
                key,
                pin,
                staged_guard,
                ..
            } = entry;
            subtree.scopes().for_each(crate::RecomposeScope::deactivate);
            if let Some(host) = live_host {
                let evicted = shared_state.insert_retained(&host, key, subtree, pin);
                drop(staged_guard);
                if !evicted.is_empty() {
                    dispose_chunks.push(DisposeSubtreeChunk::for_host(&host, evicted));
                }
            } else {
                drop(staged_guard);
                let mut subtrees = std::mem::take(spare_chunk_buf);
                subtrees.push(subtree);
                dispose_chunks.push(DisposeSubtreeChunk::new(
                    source_host,
                    source_storage_key,
                    subtrees,
                ));
            }
        }
    }
    if let Some((err, rest)) = failed {
        *retained = rest;
        return Err(err);
    }
    if shared_state.retains_any() {
        for weak_host in advance_retention_hosts.drain(..) {
            if let Some(host) = weak_host.upgrade() {
                let evicted = shared_state.advance_retention_pass(&host);
                if !evicted.is_empty() {
                    dispose_chunks.push(DisposeSubtreeChunk::for_host(&host, evicted));
                }
            }
        }
    } else {
        advance_retention_hosts.clear();
    }
    Ok(())
}

fn execute_dispose_chunk(
    applier: &mut dyn Applier,
    chunk: &mut DisposeSubtreeChunk,
) -> Result<(), NodeError> {
    while chunk.first_pending_idx < chunk.subtrees.len() {
        let subtree = &chunk.subtrees[chunk.first_pending_idx];
        if subtree.node_count() == 0 {
            chunk.first_pending_idx += 1;
            continue;
        }
        let step = if let Some(remaining) = chunk.remaining_roots.as_mut() {
            let res = dispose_remaining_roots(remaining, applier);
            if res.is_ok() {
                chunk.remaining_roots = None;
            }
            res
        } else {
            dispose_fresh_subtree_roots(subtree, applier, &mut chunk.remaining_roots)
        };
        step?;
        chunk.first_pending_idx += 1;
    }
    Ok(())
}

fn execute_dispose_chunks_in_place(
    applier: &mut dyn Applier,
    chunks: &mut [DisposeSubtreeChunk],
) -> Result<(), (usize, NodeError)> {
    for (idx, chunk) in chunks.iter_mut().enumerate() {
        if let Err(err) = execute_dispose_chunk(applier, chunk) {
            for pending in &mut chunks[idx..] {
                pending.retry = true;
                pending.preflighted = false;
            }
            return Err((idx, err));
        }
    }
    Ok(())
}

fn split_completed_chunks_on_err(
    dispose_chunks: &mut Vec<DisposeSubtreeChunk>,
    failed_chunk_idx: usize,
    completed_on_err: &mut Vec<DisposeSubtreeChunk>,
) {
    let mut remaining = dispose_chunks.split_off(failed_chunk_idx);
    completed_on_err.append(dispose_chunks);
    if let Some(first) = remaining.first_mut()
        && first.first_pending_idx > 0
    {
        let pending_tail = first.subtrees.split_off(first.first_pending_idx);
        let finished_subtrees = std::mem::replace(&mut first.subtrees, pending_tail);
        first.first_pending_idx = 0;
        completed_on_err.push(DisposeSubtreeChunk::new(
            std::rc::Weak::clone(&first.source_host),
            first.source_storage_key,
            finished_subtrees,
        ));
    }
    *dispose_chunks = remaining;
}

fn finish_disposed_chunks_outside_borrow(
    chunks: &mut Vec<DisposeSubtreeChunk>,
    spare_chunk_buf: Option<&mut Vec<crate::slot::DetachedSubtree>>,
    root_host: &SlotsHost,
    slot_hosts_to_drop: impl Iterator<Item = Rc<SlotsHost>>,
) {
    let mut touched_hosts: SmallVec<[Rc<SlotsHost>; 2]> = SmallVec::new();
    // What left last goes first.
    for chunk in chunks.iter_mut().rev() {
        for subtree in &mut chunk.subtrees {
            subtree.scopes().for_each(crate::RecomposeScope::deactivate);
        }
        if let Some(host) = chunk.live_matching_host() {
            host.finish_disposed_subtrees_in_place(&mut chunk.subtrees);
            if host.has_deferred_compaction()
                && !touched_hosts
                    .iter()
                    .any(|existing| Rc::ptr_eq(existing, &host))
            {
                touched_hosts.push(host);
            }
        } else {
            let mut lifecycle = SlotLifecycleCoordinator::default();
            for subtree in &mut chunk.subtrees {
                lifecycle.queue_subtree_disposal_in_place(subtree);
            }
            lifecycle.flush_pending_drops();
        }
    }
    if let Some(spare) = spare_chunk_buf {
        for chunk in chunks.iter_mut() {
            let cap = chunk.subtrees.capacity();
            if cap > spare.capacity() && cap <= MAX_SPARE_BATCH_ENTRIES {
                let mut reused = std::mem::take(&mut chunk.subtrees);
                reused.clear();
                *spare = reused;
            }
        }
    }
    chunks.clear();
    for host in touched_hosts {
        host.finish_deferred_compaction();
    }
    if root_host.has_deferred_compaction() {
        root_host.finish_deferred_compaction();
    }
    for host in slot_hosts_to_drop {
        drop(host);
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl CommandQueue {
    #[inline]
    pub(crate) fn apply_batch(&mut self, ctx: &ApplyBatchContext<'_>) -> Result<(), NodeError> {
        let has_disposals = self.disposals.has_work();
        let has_outside_updates = ctx.has_outside_updates();
        if !has_disposals && !has_outside_updates {
            if self.tags.is_empty() {
                return Ok(());
            }
            return self.apply_structural_fast(ctx);
        }
        self.apply_batch_with_disposals(ctx)
    }

    fn apply_structural_fast(&mut self, ctx: &ApplyBatchContext<'_>) -> Result<(), NodeError> {
        let mut applier = ctx.applier_host.borrow_dyn();
        applier.begin_bubble_batch();
        let cmd_res = self.apply_structural_in_order(&mut *applier);
        applier.end_bubble_batch();
        self.clear_structural_commands();
        if let Err(err) = cmd_res {
            self.park_disposals_on(ctx);
            return Err(err);
        }
        if self.disposals.has_work() {
            if let Err(err) = self
                .disposals
                .flush_deferred_cleanup_preserving_tail(&mut *applier)
            {
                self.park_disposals_on(ctx);
                return Err(err);
            }
            self.disposals.clear_deferred_cleanup();
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn apply_batch_with_disposals(&mut self, ctx: &ApplyBatchContext<'_>) -> Result<(), NodeError> {
        if let Some(inner) = self.disposals.inner.as_ref()
            && let Some(weak_applier) = inner.applier.as_ref()
            && !same_weak_applier_host(weak_applier, ctx.applier_host)
        {
            if weak_applier.strong_count() > 0 {
                return Err(NodeError::SlotHostUnavailable {
                    operation: "CommandQueue::apply_batch",
                    reason: "disposal batch is bound to a different live applier",
                });
            }
            return self.release_dead_batch();
        }

        let _teardown = crate::runtime::enter_state_teardown_scope();
        let mut completed_on_err = Vec::new();
        let result = self.apply_batch_in_applier(ctx, &mut completed_on_err);
        if result.is_ok() {
            if let Some(inner) = self.disposals.inner.as_mut() {
                inner.applier = None;
                finish_disposed_chunks_outside_borrow(
                    &mut inner.dispose_chunks,
                    Some(&mut inner.spare_chunk_buf),
                    ctx.root_host,
                    inner.slot_hosts.drain(..),
                );
            }
            return Ok(());
        }
        if !completed_on_err.is_empty() || ctx.root_host.has_deferred_compaction() {
            finish_disposed_chunks_outside_borrow(
                &mut completed_on_err,
                None,
                ctx.root_host,
                std::iter::empty(),
            );
        }
        result
    }

    #[cold]
    #[inline(never)]
    fn release_dead_batch(&mut self) -> Result<(), NodeError> {
        let dead = std::mem::take(&mut self.disposals);
        dead.release_resources_without_applier(None);
        self.clear_structural_commands();
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn park_disposals_on(&mut self, ctx: &ApplyBatchContext<'_>) {
        self.disposals.mark_retry_and_clear_updates();
        if self.disposals.has_work() {
            self.disposals.bind_applier(ctx.applier_host);
            let parked = std::mem::take(&mut self.disposals);
            ctx.root_host.park_disposals(parked);
        }
    }

    fn apply_batch_in_applier(
        &mut self,
        ctx: &ApplyBatchContext<'_>,
        completed_on_err: &mut Vec<DisposeSubtreeChunk>,
    ) -> Result<(), NodeError> {
        let mut applier = ctx.applier_host.borrow_dyn();

        // Preflight staged subtrees before running structural commands or unmounts.
        if let Some(inner) = self.disposals.inner.as_mut() {
            if !inner.retained.is_empty() {
                if let Err(err) = preflight_all_retained(&mut *applier, &mut inner.retained) {
                    self.clear_structural_commands();
                    self.park_disposals_on(ctx);
                    return Err(err);
                }
                preserve_retained_roots(inner);
            }
            if !inner.dispose_chunks.is_empty()
                && let Err(err) = preflight_all_chunks(&mut *applier, &mut inner.dispose_chunks)
            {
                self.clear_structural_commands();
                self.park_disposals_on(ctx);
                return Err(err);
            }
        }

        // Phase 1: structural commands.
        if !self.tags.is_empty() {
            applier.begin_bubble_batch();
            let cmd_res = self.apply_structural_in_order(&mut *applier);
            applier.end_bubble_batch();
            self.clear_structural_commands();
            if let Err(err) = cmd_res {
                self.park_disposals_on(ctx);
                return Err(err);
            }
        }

        // Phase 2: batch updates, then optional outside runtime updates.
        while let Some(update) = self.disposals.pop_update() {
            if let Err(err) = update.apply_with_cleanup(&mut *applier, &mut self.disposals) {
                self.park_disposals_on(ctx);
                return Err(err);
            }
        }
        if let Some(runtime) = ctx.outside_runtime
            && runtime.has_node_updates()
        {
            for update in runtime.take_updates() {
                if let Err(err) = update.apply_with_cleanup(&mut *applier, &mut self.disposals) {
                    self.park_disposals_on(ctx);
                    return Err(err);
                }
            }
        }

        self.apply_disposals_in_applier(&mut *applier, ctx, completed_on_err)
    }

    fn apply_disposals_in_applier(
        &mut self,
        applier: &mut dyn Applier,
        ctx: &ApplyBatchContext<'_>,
        completed_on_err: &mut Vec<DisposeSubtreeChunk>,
    ) -> Result<(), NodeError> {
        let Some(inner) = self.disposals.inner.as_mut() else {
            return Ok(());
        };
        if !inner.has_work() {
            inner.applier = None;
            return Ok(());
        }

        if !inner.retained.is_empty() || !inner.advance_retention_hosts.is_empty() {
            let pre_evict_chunks = inner.dispose_chunks.len();
            if let Err(err) = apply_retained_and_evictions(applier, ctx.shared_state, inner) {
                self.park_disposals_on(ctx);
                return Err(err);
            }
            if pre_evict_chunks < inner.dispose_chunks.len()
                && let Err(err) =
                    preflight_all_chunks(applier, &mut inner.dispose_chunks[pre_evict_chunks..])
            {
                self.park_disposals_on(ctx);
                return Err(err);
            }
        }

        if let Err((failed_idx, err)) =
            execute_dispose_chunks_in_place(applier, &mut inner.dispose_chunks)
        {
            split_completed_chunks_on_err(&mut inner.dispose_chunks, failed_idx, completed_on_err);
            self.park_disposals_on(ctx);
            return Err(err);
        }

        if let Err(err) = execute_direct_nodes(applier, &mut inner.direct_nodes) {
            completed_on_err.append(&mut inner.dispose_chunks);
            self.park_disposals_on(ctx);
            return Err(err);
        }

        if let Err(err) = inner.cleanup.flush_preserving_tail(applier) {
            completed_on_err.append(&mut inner.dispose_chunks);
            self.park_disposals_on(ctx);
            return Err(err);
        }
        inner.cleanup.clear();

        Ok(())
    }
}
