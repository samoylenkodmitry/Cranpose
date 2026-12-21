use std::{
    collections::VecDeque,
    rc::{Rc, Weak},
};

#[cfg(test)]
use super::disposal_teardown::execute_direct_nodes;
use crate::{
    Applier, ApplierHost, Command, DeferredChildCleanup, DeferredChildCleanupQueue, Key, NodeError,
    NodeId, SlotTable, SlotsHost,
    composer::{ComposerRuntimeState, movable_retain_key},
    retention::{RetainKey, RetentionPin},
    slot::{DetachedSubtree, GroupKey, PendingNodeDisposal},
    subcompose::SubcomposeDisposal,
};

pub(super) const MAX_SPARE_BATCH_ENTRIES: usize = 256;

#[inline]
pub(crate) fn same_applier_host(a: &Rc<dyn ApplierHost>, b: &Rc<dyn ApplierHost>) -> bool {
    std::ptr::addr_eq(Rc::as_ptr(a), Rc::as_ptr(b))
}

#[inline]
pub(crate) fn same_weak_applier_host(
    weak: &Weak<dyn ApplierHost>,
    live: &Rc<dyn ApplierHost>,
) -> bool {
    weak.strong_count() > 0 && std::ptr::addr_eq(weak.as_ptr(), Rc::as_ptr(live))
}

#[derive(Clone, Copy, Default)]
pub(crate) struct BatchSubtreeMark {
    pub(super) retained: usize,
    pub(super) dispose_chunks: usize,
}

impl BatchSubtreeMark {
    #[inline]
    pub(crate) const fn start() -> Self {
        Self {
            retained: 0,
            dispose_chunks: 0,
        }
    }
}

pub(crate) struct StagedRetainGuard {
    state: Weak<ComposerRuntimeState>,
    movable: Option<(Key, usize)>,
}

impl StagedRetainGuard {
    #[cold]
    #[inline(never)]
    pub(crate) fn new(state: &Rc<ComposerRuntimeState>, movable: Option<(Key, usize)>) -> Self {
        state.add_staged_retained();
        if let Some((id, source_storage_key)) = movable {
            state.movable_owners.stage_movable(id, source_storage_key);
        }
        Self {
            state: Rc::downgrade(state),
            movable,
        }
    }
}

impl Drop for StagedRetainGuard {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            state.sub_staged_retained();
            if let Some((id, source_storage_key)) = self.movable {
                state.movable_owners.unstage_movable(id, source_storage_key);
            }
        }
    }
}

pub(super) struct StagedRetainEntry {
    pub(super) source_host: Weak<SlotsHost>,
    pub(super) source_storage_key: usize,
    pub(super) subtree: DetachedSubtree,
    pub(super) key: RetainKey,
    pub(super) pin: RetentionPin,
    pub(super) staged_guard: StagedRetainGuard,
    pub(super) retry: bool,
    pub(super) preflighted: bool,
}

impl StagedRetainEntry {
    pub(super) fn live_matching_host(&self) -> Option<Rc<SlotsHost>> {
        self.source_host
            .upgrade()
            .filter(|host| host.storage_key() == self.source_storage_key)
    }
}

pub(super) struct DisposeSubtreeChunk {
    pub(super) source_host: Weak<SlotsHost>,
    pub(super) source_storage_key: usize,
    pub(super) subtrees: Vec<DetachedSubtree>,
    pub(super) first_pending_idx: usize,
    pub(super) remaining_roots: Option<Vec<PendingNodeDisposal>>,
    pub(super) retry: bool,
    pub(super) preflighted: bool,
}

impl DisposeSubtreeChunk {
    pub(super) fn new(
        source_host: Weak<SlotsHost>,
        source_storage_key: usize,
        subtrees: Vec<DetachedSubtree>,
    ) -> Self {
        Self {
            source_host,
            source_storage_key,
            subtrees,
            first_pending_idx: 0,
            remaining_roots: None,
            retry: false,
            preflighted: false,
        }
    }

    pub(super) fn for_host(host: &Rc<SlotsHost>, subtrees: Vec<DetachedSubtree>) -> Self {
        Self::new(Rc::downgrade(host), host.storage_key(), subtrees)
    }

    pub(super) fn live_matching_host(&self) -> Option<Rc<SlotsHost>> {
        self.source_host
            .upgrade()
            .filter(|host| host.storage_key() == self.source_storage_key)
    }

    pub(super) fn can_append_for(&self, storage_key: usize) -> bool {
        self.source_storage_key == storage_key
            && !self.preflighted
            && !self.retry
            && self.first_pending_idx == 0
            && self.remaining_roots.is_none()
    }

    pub(super) fn append_teardown_roots(&self, out: &mut Vec<PendingNodeDisposal>) {
        let pending = &self.subtrees[self.first_pending_idx..];
        let mut iter = pending.iter();
        if let Some(first) = iter.next() {
            if let Some(remaining) = self.remaining_roots.as_deref() {
                out.extend(remaining.iter().rev().copied());
            } else {
                first.append_disposal_roots(out);
            }
        }
        for subtree in iter {
            subtree.append_disposal_roots(out);
        }
    }
}

#[derive(Default)]
pub(super) struct DisposalBatchInner {
    pub(super) applier: Option<Weak<dyn ApplierHost>>,
    pub(super) updates: VecDeque<Command>,
    pub(super) retained: Vec<StagedRetainEntry>,
    pub(super) dispose_chunks: Vec<DisposeSubtreeChunk>,
    pub(super) direct_nodes: Vec<PendingNodeDisposal>,
    pub(super) slot_hosts: Vec<Rc<SlotsHost>>,
    pub(super) advance_retention_hosts: Vec<Weak<SlotsHost>>,
    pub(super) cleanup: DeferredChildCleanupQueue,
    pub(super) spare_chunk_buf: Vec<DetachedSubtree>,
    pub(super) latched_error: Option<NodeError>,
}

impl DisposalBatchInner {
    #[inline]
    pub(super) fn has_work(&self) -> bool {
        !self.updates.is_empty()
            || !self.retained.is_empty()
            || !self.dispose_chunks.is_empty()
            || !self.direct_nodes.is_empty()
            || !self.slot_hosts.is_empty()
            || !self.advance_retention_hosts.is_empty()
            || self.cleanup.has_pending()
    }

    #[cfg(test)]
    pub(super) fn clear(&mut self) {
        self.applier = None;
        self.updates.clear();
        self.retained.clear();
        self.dispose_chunks.clear();
        self.direct_nodes.clear();
        self.slot_hosts.clear();
        self.advance_retention_hosts.clear();
        self.cleanup.clear();
        self.spare_chunk_buf.clear();
        self.latched_error = None;
    }

    fn within_spare_capacity(&self) -> bool {
        self.updates.capacity() <= MAX_SPARE_BATCH_ENTRIES
            && self.retained.capacity() <= MAX_SPARE_BATCH_ENTRIES
            && self.dispose_chunks.capacity() <= MAX_SPARE_BATCH_ENTRIES
            && self.direct_nodes.capacity() <= MAX_SPARE_BATCH_ENTRIES
            && self.slot_hosts.capacity() <= MAX_SPARE_BATCH_ENTRIES
            && self.advance_retention_hosts.capacity() <= MAX_SPARE_BATCH_ENTRIES
            && self.cleanup.capacity() <= MAX_SPARE_BATCH_ENTRIES
            && self.spare_chunk_buf.capacity() <= MAX_SPARE_BATCH_ENTRIES
    }

    fn bind_applier(&mut self, applier: &Rc<dyn ApplierHost>) {
        if self.applier.is_none() {
            self.applier = Some(Rc::downgrade(applier));
        }
    }

    pub(super) fn push_dispose_single_weak(
        &mut self,
        source_host: Weak<SlotsHost>,
        source_storage_key: usize,
        subtree: DetachedSubtree,
    ) {
        if let Some(last) = self.dispose_chunks.last_mut()
            && last.can_append_for(source_storage_key)
        {
            last.subtrees.push(subtree);
            return;
        }
        let mut subtrees = std::mem::take(&mut self.spare_chunk_buf);
        subtrees.push(subtree);
        self.dispose_chunks.push(DisposeSubtreeChunk::new(
            source_host,
            source_storage_key,
            subtrees,
        ));
    }

    fn push_advance_retention_host(&mut self, host: &Rc<SlotsHost>) {
        if !self.advance_retention_hosts.iter().any(|existing| {
            existing
                .upgrade()
                .is_some_and(|live| Rc::ptr_eq(&live, host))
        }) {
            self.advance_retention_hosts.push(Rc::downgrade(host));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StagedRetainScope {
    SameHost,
    AnyHost,
}

pub(crate) struct StagedRetainSubtree {
    pub(crate) source_host: Weak<SlotsHost>,
    pub(crate) source_storage_key: usize,
    pub(crate) key: RetainKey,
    pub(crate) pin: RetentionPin,
    pub(crate) staged_guard: StagedRetainGuard,
    pub(crate) subtree: DetachedSubtree,
}

#[derive(Default)]
pub(crate) struct DisposalBatch {
    pub(super) inner: Option<Box<DisposalBatchInner>>,
}

impl DisposalBatch {
    #[cold]
    #[inline(never)]
    pub(crate) fn latch_error(&mut self, err: NodeError) {
        let inner = self.inner_mut();
        if inner.latched_error.is_none() {
            inner.latched_error = Some(err);
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn take_latched_error(&mut self) -> Option<NodeError> {
        self.inner.as_mut()?.latched_error.take()
    }

    #[inline]
    pub(crate) fn bind_applier(&mut self, applier: &Rc<dyn ApplierHost>) {
        if let Some(inner) = self.inner.as_mut() {
            inner.bind_applier(applier);
        }
    }

    #[inline]
    pub(crate) fn has_work(&self) -> bool {
        self.inner
            .as_deref()
            .is_some_and(DisposalBatchInner::has_work)
    }

    #[inline]
    pub(crate) fn has_spare_storage(&self) -> bool {
        self.inner.is_some()
    }

    #[inline]
    pub(crate) fn within_spare_capacity(&self) -> bool {
        self.inner
            .as_deref()
            .is_none_or(DisposalBatchInner::within_spare_capacity)
    }

    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        if let Some(inner) = self.inner.as_mut() {
            inner.clear();
        }
    }

    #[cfg(test)]
    pub(crate) fn flush_direct_nodes(
        &mut self,
        applier: &mut dyn Applier,
    ) -> Result<(), NodeError> {
        let Some(inner) = self.inner.as_mut() else {
            return Ok(());
        };
        execute_direct_nodes(applier, &mut inner.direct_nodes)
    }

    #[cold]
    #[inline(never)]
    fn inner_mut(&mut self) -> &mut DisposalBatchInner {
        self.inner.get_or_insert_with(Box::default)
    }

    #[inline]
    pub(crate) fn subtree_mark(&self) -> BatchSubtreeMark {
        self.inner
            .as_deref()
            .map_or(BatchSubtreeMark::start(), |inner| BatchSubtreeMark {
                retained: inner.retained.len(),
                dispose_chunks: inner.dispose_chunks.len(),
            })
    }

    #[inline]
    pub(crate) fn has_subtrees_past(&self, mark: BatchSubtreeMark) -> bool {
        self.inner.as_deref().is_some_and(|inner| {
            inner.retained.len() > mark.retained || inner.dispose_chunks.len() > mark.dispose_chunks
        })
    }

    pub(crate) fn has_staged_retained(&self, target_key: RetainKey) -> bool {
        self.inner
            .as_deref()
            .is_some_and(|inner| inner.retained.iter().any(|entry| entry.key == target_key))
    }

    pub(crate) fn has_subtrees_for_host(&self, storage_key: usize) -> bool {
        self.inner.as_deref().is_some_and(|inner| {
            inner
                .retained
                .iter()
                .any(|entry| entry.source_storage_key == storage_key)
                || inner
                    .dispose_chunks
                    .iter()
                    .any(|chunk| chunk.source_storage_key == storage_key)
        })
    }

    pub(crate) fn push_update(&mut self, applier: &Rc<dyn ApplierHost>, update: Command) {
        let inner = self.inner_mut();
        inner.bind_applier(applier);
        inner.updates.push_back(update);
    }

    #[inline]
    pub(super) fn pop_update(&mut self) -> Option<Command> {
        self.inner.as_mut()?.updates.pop_front()
    }

    pub(crate) fn push_dispose_chunk_weak(
        &mut self,
        applier: &Rc<dyn ApplierHost>,
        source_host: Weak<SlotsHost>,
        source_storage_key: usize,
        subtrees: Vec<DetachedSubtree>,
    ) {
        if subtrees.is_empty() {
            return;
        }
        let inner = self.inner_mut();
        inner.bind_applier(applier);
        inner.dispose_chunks.push(DisposeSubtreeChunk::new(
            source_host,
            source_storage_key,
            subtrees,
        ));
    }

    pub(crate) fn push_dispose_subtree_weak(
        &mut self,
        applier: &Rc<dyn ApplierHost>,
        source_host: Weak<SlotsHost>,
        source_storage_key: usize,
        subtree: DetachedSubtree,
    ) {
        let inner = self.inner_mut();
        inner.bind_applier(applier);
        inner.push_dispose_single_weak(source_host, source_storage_key, subtree);
    }

    pub(crate) fn push_retain_subtree_weak(
        &mut self,
        applier: &Rc<dyn ApplierHost>,
        entry: StagedRetainSubtree,
    ) {
        let inner = self.inner_mut();
        inner.bind_applier(applier);
        inner.retained.push(StagedRetainEntry {
            source_host: entry.source_host,
            source_storage_key: entry.source_storage_key,
            subtree: entry.subtree,
            key: entry.key,
            pin: entry.pin,
            staged_guard: entry.staged_guard,
            retry: false,
            preflighted: false,
        });
    }

    pub(crate) fn push_direct_node(
        &mut self,
        applier: &Rc<dyn ApplierHost>,
        node: PendingNodeDisposal,
    ) {
        let inner = self.inner_mut();
        inner.bind_applier(applier);
        inner.direct_nodes.push(node);
    }

    pub(crate) fn push_direct_nodes(
        &mut self,
        applier: &Rc<dyn ApplierHost>,
        nodes: Vec<PendingNodeDisposal>,
    ) {
        if nodes.is_empty() {
            return;
        }
        let inner = self.inner_mut();
        inner.bind_applier(applier);
        inner.direct_nodes.extend(nodes);
    }

    pub(crate) fn push_subcompose_disposal(
        &mut self,
        applier: &Rc<dyn ApplierHost>,
        disposal: SubcomposeDisposal,
    ) {
        if disposal.nodes.is_empty() && disposal.slot_hosts.is_empty() {
            return;
        }
        let inner = self.inner_mut();
        inner.bind_applier(applier);
        if !disposal.nodes.is_empty() {
            let borrowed = applier.borrow_dyn();
            inner.direct_nodes.extend(
                disposal
                    .nodes
                    .into_iter()
                    .map(|id| PendingNodeDisposal::new(id, borrowed.node_generation(id))),
            );
        }
        inner.slot_hosts.extend(disposal.slot_hosts);
    }

    pub(crate) fn note_advance_retention_host(
        &mut self,
        applier: &Rc<dyn ApplierHost>,
        host: &Rc<SlotsHost>,
    ) {
        let inner = self.inner_mut();
        inner.bind_applier(applier);
        inner.push_advance_retention_host(host);
    }

    pub(crate) fn push_deferred_child(&mut self, cleanup: DeferredChildCleanup) {
        self.inner_mut().cleanup.push(cleanup);
    }

    pub(crate) fn preserve_deferred_child(&mut self, child_id: NodeId, generation: u32) {
        self.inner_mut().cleanup.preserve(child_id, generation);
    }

    pub(crate) fn flush_deferred_cleanup(
        &mut self,
        applier: &mut dyn Applier,
    ) -> Result<(), NodeError> {
        let Some(inner) = self.inner.as_mut() else {
            return Ok(());
        };
        inner.cleanup.flush(applier)
    }

    pub(crate) fn flush_deferred_cleanup_preserving_tail(
        &mut self,
        applier: &mut dyn Applier,
    ) -> Result<(), NodeError> {
        let Some(inner) = self.inner.as_mut() else {
            return Ok(());
        };
        inner.cleanup.flush_preserving_tail(applier)
    }

    #[inline]
    pub(crate) fn clear_deferred_cleanup(&mut self) {
        if let Some(inner) = self.inner.as_mut() {
            inner.cleanup.clear();
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn prepare_for_host_abandon(
        &mut self,
        table: &mut SlotTable,
        storage_key: usize,
        abandoned_host: &SlotsHost,
    ) {
        let Some(inner) = self.inner.as_mut() else {
            return;
        };
        inner.updates.clear();
        let mut idx = 0;
        while idx < inner.retained.len() {
            if inner.retained[idx].source_storage_key == storage_key {
                let entry = inner.retained.remove(idx);
                table.invalidate_detached_subtree_anchors(&entry.subtree);
                entry
                    .subtree
                    .scopes()
                    .for_each(crate::RecomposeScope::deactivate);
                inner.push_dispose_single_weak(
                    entry.source_host,
                    entry.source_storage_key,
                    entry.subtree,
                );
            } else {
                inner.retained[idx].retry = true;
                inner.retained[idx].preflighted = false;
                idx += 1;
            }
        }
        for chunk in &mut inner.dispose_chunks {
            chunk.retry = true;
            chunk.preflighted = false;
            if chunk.source_storage_key == storage_key {
                for subtree in &chunk.subtrees[chunk.first_pending_idx..] {
                    table.invalidate_detached_subtree_anchors(subtree);
                }
            }
        }
        inner.advance_retention_hosts.retain(|host| {
            !std::ptr::eq(host.as_ptr(), abandoned_host)
                && host
                    .upgrade()
                    .is_some_and(|h| h.storage_key() != storage_key)
        });
    }

    pub(crate) fn mark_retry_and_clear_updates(&mut self) {
        let Some(inner) = self.inner.as_mut() else {
            return;
        };
        inner.updates.clear();
        for entry in &mut inner.retained {
            entry.retry = true;
            entry.preflighted = false;
        }
        for chunk in &mut inner.dispose_chunks {
            chunk.retry = true;
            chunk.preflighted = false;
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn take_staged_retained(
        &mut self,
        host: &SlotsHost,
        target_key: RetainKey,
        group_key: GroupKey,
        scope: StagedRetainScope,
        resolve_weak: impl FnOnce() -> Weak<SlotsHost>,
    ) -> Option<DetachedSubtree> {
        let inner = self.inner.as_mut()?;
        let host_key = host.storage_key();
        let idx = inner.retained.iter().position(|entry| {
            entry.key == target_key
                && (entry.source_storage_key == host_key || scope == StagedRetainScope::AnyHost)
        })?;
        if inner.retained[idx].source_storage_key == host_key {
            let ready = host.with_write_session(|slots| {
                slots.retained_restore_ready(group_key, &mut inner.retained[idx].subtree)
            });
            if !ready {
                return None;
            }
            return Some(inner.retained.remove(idx).subtree);
        }
        let mut entry = inner.retained.remove(idx);
        if let Some(source) = entry.live_matching_host() {
            source
                .borrow_mut()
                .invalidate_detached_subtree_anchors(&entry.subtree);
        }
        let ready = host.with_write_session(|slots| {
            slots.retained_restore_ready(group_key, &mut entry.subtree)
        });
        if ready {
            return Some(entry.subtree);
        }
        log::error!(
            "movable content {group_key:?} could not be taken over from staged batch by destination host"
        );
        inner.push_dispose_single_weak(resolve_weak(), host_key, entry.subtree);
        None
    }

    pub(crate) fn take_staged_retained_movable(
        &mut self,
        id: Key,
        owner_host: Option<usize>,
    ) -> Option<(Rc<SlotsHost>, DetachedSubtree)> {
        let inner = self.inner.as_mut()?;
        let target_key = movable_retain_key(id);
        let idx = inner.retained.iter().position(|entry| {
            entry.key == target_key
                && owner_host.is_none_or(|expected| entry.source_storage_key == expected)
        })?;
        let entry = inner.retained.remove(idx);
        let host = entry.live_matching_host()?;
        Some((host, entry.subtree))
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn insert_parked_at(
        &mut self,
        insert_at: BatchSubtreeMark,
        parked: Self,
        current_applier: &Rc<dyn ApplierHost>,
    ) -> Result<(), NodeError> {
        let Some(mut parked_inner) = parked.inner else {
            return Ok(());
        };
        if !parked_inner.has_work() {
            return Ok(());
        }
        if let Some(bound_weak) = parked_inner.applier.as_ref() {
            match bound_weak.upgrade() {
                Some(bound) if !same_applier_host(&bound, current_applier) => {
                    return Err(NodeError::SlotHostUnavailable {
                        operation: "DisposalBatch::insert_parked_at",
                        reason: "parked disposal batch belongs to a different live applier",
                    });
                }
                None => {
                    let dead_batch = Self {
                        inner: Some(parked_inner),
                    };
                    dead_batch.release_resources_without_applier(None);
                    return Ok(());
                }
                Some(_) => {}
            }
        }
        let target = self.inner_mut();
        target.bind_applier(current_applier);
        parked_inner.updates.append(&mut target.updates);
        target.updates = parked_inner.updates;
        splice_vec_at(
            &mut target.retained,
            parked_inner.retained,
            insert_at.retained,
        );
        splice_vec_at(
            &mut target.dispose_chunks,
            parked_inner.dispose_chunks,
            insert_at.dispose_chunks,
        );
        parked_inner.direct_nodes.append(&mut target.direct_nodes);
        target.direct_nodes = parked_inner.direct_nodes;
        parked_inner.slot_hosts.append(&mut target.slot_hosts);
        target.slot_hosts = parked_inner.slot_hosts;
        for host_weak in parked_inner.advance_retention_hosts {
            if let Some(host) = host_weak.upgrade() {
                target.push_advance_retention_host(&host);
            }
        }
        target.cleanup.prepend(parked_inner.cleanup);
        Ok(())
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn append_parked(&mut self, other: Self) {
        let Some(mut other_inner) = other.inner else {
            return;
        };
        if !other_inner.has_work() {
            return;
        }
        let target = self.inner_mut();
        if target.applier.is_none() {
            target.applier = other_inner.applier.take();
        }
        target.updates.append(&mut other_inner.updates);
        target.retained.append(&mut other_inner.retained);
        target
            .dispose_chunks
            .append(&mut other_inner.dispose_chunks);
        target.direct_nodes.append(&mut other_inner.direct_nodes);
        target.slot_hosts.append(&mut other_inner.slot_hosts);
        for host_weak in other_inner.advance_retention_hosts {
            if let Some(host) = host_weak.upgrade() {
                target.push_advance_retention_host(&host);
            }
        }
        target.cleanup.append(other_inner.cleanup);
    }
}

fn splice_vec_at<T>(target: &mut Vec<T>, mut prefix: Vec<T>, insert_at: usize) {
    if prefix.is_empty() {
        return;
    }
    let clamped = insert_at.min(target.len());
    if clamped == 0 {
        prefix.append(target);
        *target = prefix;
    } else {
        let tail = target.split_off(clamped);
        target.extend(prefix);
        target.extend(tail);
    }
}
