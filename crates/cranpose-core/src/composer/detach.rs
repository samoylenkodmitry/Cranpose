// Capture of detached subtrees into the pass's DisposalBatch and host/applier
// binding validation.

use std::rc::{Rc, Weak};

use super::{
    ComposerRuntimeState, bind_slots_host_to_runtime_state, movable_owners::movable_hooks,
};
use crate::{
    ApplierHost, ComposerCore, NodeError, RecomposeScope, RetentionMode, ScopeId, SlotTable,
    SlotsHost,
    retention::{RetainKey, RetentionPin},
    slot::{DetachedSubtree, PendingNodeDisposal},
};

#[inline]
pub(super) fn resolve_infallible_slot_binding(
    shared_state: Rc<ComposerRuntimeState>,
    slots: Rc<SlotsHost>,
    applier: &Rc<dyn ApplierHost>,
) -> (Rc<ComposerRuntimeState>, Rc<SlotsHost>) {
    if shared_state.matches_live_applier(applier) {
        let bound_slots = bind_slots_host_to_runtime_state(&shared_state, &slots);
        return (shared_state, bound_slots);
    }
    resolve_infallible_slot_binding_slow(shared_state, slots, applier)
}

#[cold]
#[inline(never)]
fn resolve_infallible_slot_binding_slow(
    shared_state: Rc<ComposerRuntimeState>,
    slots: Rc<SlotsHost>,
    applier: &Rc<dyn ApplierHost>,
) -> (Rc<ComposerRuntimeState>, Rc<SlotsHost>) {
    if !shared_state.matches_or_unbound_applier(applier) {
        log::error!(
            "runtime state is already bound to a different live applier; isolating with fresh slots and state"
        );
        let isolated_state = fresh_state_for(applier);
        let isolated_slots = Rc::new(SlotsHost::new(SlotTable::new()));
        isolated_state.bind_slots_host(&isolated_slots);
        return (isolated_state, isolated_slots);
    }
    let shared_state = if shared_state.was_bound_to_dead_applier() {
        fresh_state_for(applier)
    } else {
        bind_applier(&shared_state, applier);
        shared_state
    };
    let bound_slots = bind_slots_host_to_runtime_state(&shared_state, &slots);
    (shared_state, bound_slots)
}

// Out of line: only a composer whose state another applier holds, or a dead
// one held, starts from a fresh state.
#[inline(never)]
fn fresh_state_for(applier: &Rc<dyn ApplierHost>) -> Rc<ComposerRuntimeState> {
    let state = Rc::new(ComposerRuntimeState::default());
    bind_applier(&state, applier);
    state
}

fn bind_applier(state: &ComposerRuntimeState, applier: &Rc<dyn ApplierHost>) {
    if let Err(err) = state.try_bind_applier_host(applier, "Composer::new") {
        log::error!("failed to bind applier host: {err}");
    }
}

pub(super) fn resolve_fallible_slot_state(
    slots: &Rc<SlotsHost>,
    applier: &Rc<dyn ApplierHost>,
    fallback_state: impl FnOnce() -> Rc<ComposerRuntimeState>,
    operation: &'static str,
) -> Result<Rc<ComposerRuntimeState>, NodeError> {
    if let Some(existing_state) = slots.runtime_state() {
        if existing_state.matches_live_applier(applier) {
            return Ok(existing_state);
        }
        if existing_state.has_live_applier_host() {
            existing_state.try_bind_applier_host(applier, operation)?;
            return Ok(existing_state);
        }
        if existing_state.was_bound_to_dead_applier() {
            let target = fallback_state();
            target.try_bind_applier_host(applier, operation)?;
            if slots.has_active_pass() {
                return Err(NodeError::SlotHostUnavailable {
                    operation,
                    reason: "slot pass is active",
                });
            }
            if !slots.rebind_orphaned_runtime_state(&target) {
                return Err(NodeError::SlotHostUnavailable {
                    operation,
                    reason: "slot host is already bound to a different live applier",
                });
            }
            target.bind_slots_host(slots);
            return Ok(target);
        }
        existing_state.try_bind_applier_host(applier, operation)?;
        return Ok(existing_state);
    }
    let target = fallback_state();
    target.try_bind_applier_host(applier, operation)?;
    target.bind_slots_host(slots);
    Ok(target)
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl ComposerCore {
    #[cold]
    #[inline(never)]
    pub(super) fn weak_slots_host(&self, host: &SlotsHost) -> Weak<SlotsHost> {
        let key = host.storage_key();
        if self.slots.storage_key() == key {
            return Rc::downgrade(&self.slots);
        }
        if let Some(weak) = self.slot_hosts.find_weak_by_key(key) {
            return weak;
        }
        self.shared_state.weak_live_host(key).unwrap_or_default()
    }

    pub(super) fn capture_direct_nodes(&self, nodes: Vec<PendingNodeDisposal>) {
        if !nodes.is_empty() {
            self.commands
                .borrow_mut()
                .queue_mut()
                .disposals
                .push_direct_nodes(&self.applier, nodes);
        }
    }

    pub(super) fn capture_dispose_subtrees(
        &self,
        slots_host: &Rc<SlotsHost>,
        subtrees: Vec<DetachedSubtree>,
    ) {
        if subtrees.is_empty() {
            return;
        }
        self.commands
            .borrow_mut()
            .queue_mut()
            .disposals
            .push_dispose_chunk_weak(
                &self.applier,
                Rc::downgrade(slots_host),
                slots_host.storage_key(),
                subtrees,
            );
    }

    pub(super) fn capture_dispose_subtree(&self, slots_host: &SlotsHost, subtree: DetachedSubtree) {
        let weak = self.weak_slots_host(slots_host);
        self.commands
            .borrow_mut()
            .queue_mut()
            .disposals
            .push_dispose_subtree_weak(&self.applier, weak, slots_host.storage_key(), subtree);
    }

    #[cold]
    #[inline(never)]
    pub(super) fn capture_detached_children(
        &self,
        slots_host: &SlotsHost,
        parent_scope: Option<ScopeId>,
        detached: Vec<DetachedSubtree>,
    ) {
        let hooks = movable_hooks();
        let all_plain_dispose = detached.iter().all(|subtree| {
            subtree
                .root_scope()
                .map_or_default(RecomposeScope::retention_mode)
                == RetentionMode::DisposeWhenInactive
                && (hooks.is_none() || !subtree.contains_movable_group())
        });
        if all_plain_dispose {
            let weak = self.weak_slots_host(slots_host);
            self.commands
                .borrow_mut()
                .queue_mut()
                .disposals
                .push_dispose_chunk_weak(&self.applier, weak, slots_host.storage_key(), detached);
            return;
        }
        for mut subtree in detached {
            let retention_mode = subtree
                .root_scope()
                .map_or_default(RecomposeScope::retention_mode);
            if let Some(hooks) = hooks
                && (hooks.split_detached_child_movables)(
                    self,
                    slots_host,
                    &mut subtree,
                    retention_mode,
                )
            {
                (hooks.handle_detached_movable)(self, slots_host, subtree);
                continue;
            }
            match retention_mode {
                RetentionMode::DisposeWhenInactive => {
                    self.capture_dispose_subtree(slots_host, subtree);
                }
                RetentionMode::RetainWhenInactive => {
                    self.capture_retain_subtree(slots_host, parent_scope, subtree);
                }
            }
        }
    }

    pub(super) fn capture_retain_subtree(
        &self,
        slots_host: &SlotsHost,
        parent_scope: Option<ScopeId>,
        subtree: DetachedSubtree,
    ) {
        let Some(root_key) = subtree.root_key_checked() else {
            log::error!("retention rejected detached subtree without a root group");
            self.capture_dispose_subtree(slots_host, subtree);
            return;
        };
        let pin = if root_key.is_movable() {
            RetentionPin::Pinned
        } else {
            RetentionPin::Unpinned
        };
        let host_key = slots_host.storage_key();
        let key = RetainKey::for_group(parent_scope, root_key);
        let staged_guard = crate::StagedRetainGuard::new(
            &self.shared_state,
            root_key.movable_id().map(|id| (id, host_key)),
        );
        let weak = self.weak_slots_host(slots_host);
        self.commands
            .borrow_mut()
            .queue_mut()
            .disposals
            .push_retain_subtree_weak(
                &self.applier,
                crate::StagedRetainSubtree {
                    source_host: weak,
                    source_storage_key: host_key,
                    key,
                    pin,
                    staged_guard,
                    subtree,
                },
            );
    }

    #[inline]
    pub(super) fn take_staged_retained(
        &self,
        host: &SlotsHost,
        retain_key: RetainKey,
        group_key: crate::slot::GroupKey,
        scope: crate::StagedRetainScope,
    ) -> Option<DetachedSubtree> {
        if !self.shared_state.stages_any() {
            return None;
        }
        self.commands
            .borrow_mut()
            .queue_mut()
            .disposals
            .take_staged_retained(host, retain_key, group_key, scope, || {
                self.weak_slots_host(host)
            })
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
