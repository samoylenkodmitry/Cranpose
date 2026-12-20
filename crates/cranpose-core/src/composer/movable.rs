// Movable content coordination across slot tables during a composition pass.

use std::rc::{Rc, Weak};

use super::{
    ComposerRuntimeState, DroppedMovable,
    movable_owners::{MovableHooks, MovableOwners, install_movable_hooks, movable_hooks},
};
use crate::{
    AnchorId, Composer, ComposerCore, Key, NodeError, RecomposeScope, RecomposeScopeInner,
    RetentionMode, SlotsHost, retention::RetainKey,
};

static MOVABLE_HOOKS: MovableHooks = MovableHooks {
    split_detached_child_movables: ComposerCore::split_detached_child_movables,
    handle_detached_movable: ComposerCore::handle_detached_movable_in_host,
    settle_pass: Composer::settle_pass_movables_slow,
    forget_movables: Composer::forget_movables_slow,
    forget_host: MovableOwners::forget_disposed_in_table,
    clear_host: MovableOwners::clear_host_slow,
};

pub(crate) fn enable_movable_hooks() {
    install_movable_hooks(&MOVABLE_HOOKS);
}

pub(super) struct GroupEntry {
    pub(super) key: crate::slot::GroupKey,
    // Boxed: a restore is rare, and the entry moves on every call.
    pub(super) restored: Option<Box<crate::slot::DetachedSubtree>>,
    pub(super) placeholder_for: Option<crate::slot::GroupKey>,
}

pub(super) fn movable_retain_key(id: Key) -> RetainKey {
    RetainKey::for_group(
        None,
        crate::slot::GroupKey::new(crate::slot::MOVABLE_STATIC_KEY, Some(id), 0),
    )
}

pub(crate) struct PendingMovable {
    pub(crate) key: crate::slot::GroupKey,
    pub(crate) placeholder: AnchorId,
    pub(crate) parent_scope: Option<Weak<RecomposeScopeInner>>,
    pub(crate) woken: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MovableLookup {
    // First `show()` of a freshly created `rememberMovableContentOf` handle:
    // its private identity cannot be retained or attached in any slot table.
    FreshUnshown,
    // `rememberMovableContentOf` handle shown only in its owning slot table.
    OwnerHostOnly,
    // Keyed movable content or a handle shown across slot tables.
    AnyHost,
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl Composer {
    pub(crate) fn shared_state_weak(&self) -> Weak<ComposerRuntimeState> {
        Rc::downgrade(&self.core.shared_state)
    }

    pub(crate) fn active_slots_host_storage_key(&self) -> usize {
        self.active_slots_host().storage_key()
    }

    pub(super) fn wake_sites_whose_movable_arrived(&self) {
        if !self.core.shared_state.movable_owners.has_pending_any() {
            return;
        }
        self.wake_sites_whose_movable_arrived_slow();
    }

    #[cold]
    #[inline(never)]
    fn wake_sites_whose_movable_arrived_slow(&self) {
        let pending = self.core.shared_state.movable_owners.take_all_pending();
        if pending.is_empty() {
            return;
        }
        let mut waiting = Vec::new();
        for (host_key, mut site) in pending {
            let Some(slots) = self.core.shared_state.host_for_storage_key(host_key) else {
                continue;
            };
            if !slots.borrow().group_is_active(site.placeholder) {
                continue;
            }
            let retain_key = RetainKey::for_group(None, site.key);
            if !self.core.shared_state.movable_retained_anywhere(retain_key) {
                site.woken = false;
                waiting.push((host_key, site));
                continue;
            }
            match site.parent_scope.as_ref().and_then(RecomposeScope::upgrade) {
                Some(scope) if scope.is_effectively_active() => {
                    if !site.woken {
                        scope.force_recompose();
                        scope.invalidate();
                        site.woken = true;
                        waiting.push((host_key, site));
                    } else if scope.is_invalid() || self.core.root_render_requested.get() {
                        waiting.push((host_key, site));
                    }
                }
                Some(_) => {}
                None => log::error!(
                    "movable content {:?} arrived for a site whose scope is gone",
                    site.key
                ),
            }
        }
        self.core
            .shared_state
            .movable_owners
            .restore_pending(waiting);
    }

    pub(crate) fn forget_movables(&self, ids: &[Key]) -> Result<(), NodeError> {
        if let Some(hooks) = movable_hooks() {
            (hooks.forget_movables)(self, ids)?;
        }
        Ok(())
    }

    fn forget_movables_slow(&self, ids: &[Key]) -> Result<(), NodeError> {
        let _pass = self.core.shared_state.movable_owners.enter_pass();
        for id in ids {
            let Some((host, subtree)) = self.core.shared_state.take_retained_movable(*id) else {
                continue;
            };
            self.core.dispose_movable_subtree_in_host(&host, subtree)?;
            self.core.shared_state.note_pending_disposal_host(&host);
            host.flush_pending_drops();
        }
        if !self.core.shared_state.movable_owners.in_nested_pass() {
            self.dispose_dropped_movable_owners()?;
        }
        Ok(())
    }

    pub(super) fn settle_pass_movables(&self, slots: &SlotsHost) -> Result<(), NodeError> {
        slots.flush_pending_drops();
        if let Some(hooks) = movable_hooks() {
            (hooks.settle_pass)(self)?;
        }
        Ok(())
    }

    fn settle_pass_movables_slow(&self) -> Result<(), NodeError> {
        self.wake_sites_whose_movable_arrived();
        if !self.core.shared_state.movable_owners.in_nested_pass() {
            self.dispose_dropped_movable_owners()?;
        }
        Ok(())
    }

    pub(super) fn dispose_dropped_movable_owners(&self) -> Result<(), NodeError> {
        if !self.core.shared_state.movable_owners.has_dropped() {
            return Ok(());
        }
        self.dispose_dropped_movable_owners_slow()
    }

    #[cold]
    #[inline(never)]
    fn dispose_dropped_movable_owners_slow(&self) -> Result<(), NodeError> {
        let mut deferred = Vec::new();
        while let Some(dropped) = self.core.shared_state.movable_owners.pop_dropped() {
            if self.core.shared_state.has_pending_movable(dropped.id)
                && self
                    .core
                    .shared_state
                    .movable_retained_anywhere(movable_retain_key(dropped.id))
            {
                deferred.push(dropped);
                continue;
            }
            if let Some((host, subtree)) = self
                .core
                .shared_state
                .take_retained_movable_in(dropped.id, dropped.owner_host)
            {
                self.core.dispose_movable_subtree_in_host(&host, subtree)?;
                self.core.shared_state.note_pending_disposal_host(&host);
                host.flush_pending_drops();
            } else if self
                .core
                .shared_state
                .host_holding_movable_in(dropped.id, dropped.owner_host)
                .is_some()
            {
                self.core
                    .shared_state
                    .movable_owners
                    .note_disposed_attached(dropped.id);
            }
        }
        if !deferred.is_empty() {
            self.core
                .shared_state
                .movable_owners
                .requeue_dropped(deferred);
        }
        Ok(())
    }

    pub(super) fn resolve_movable_group_entry(
        &self,
        host: &Rc<SlotsHost>,
        key: crate::slot::GroupKey,
        lookup: MovableLookup,
    ) -> GroupEntry {
        let retain_key = RetainKey::for_group(None, key);
        let restored = self
            .core
            .shared_state
            .take_retained(host, retain_key, key)
            .or_else(|| {
                (lookup == MovableLookup::AnyHost)
                    .then(|| self.take_movable_from_another_table(host, retain_key, key))
                    .flatten()
            })
            .map(Box::new);
        if restored.is_some() {
            return GroupEntry {
                key,
                restored,
                placeholder_for: None,
            };
        }
        let attached_elsewhere = self.movable_attached_elsewhere(host, key, lookup);
        if !attached_elsewhere {
            return GroupEntry {
                key,
                restored: None,
                placeholder_for: None,
            };
        }
        let id = key.explicit_key().unwrap_or_default();
        let placeholder = host.with_write_session(|slots| {
            slots.reserve_group_key(crate::slot::GroupKeySeed::movable_placeholder(id))
        });
        GroupEntry {
            key: placeholder,
            restored: None,
            placeholder_for: Some(key),
        }
    }

    // Movable content that was let go by a parent composed in another slot
    // table -- a `SubcomposeLayout`'s, or the one a subcomposition owns -- is
    // retained there, not here. Bring it over: the table that held it lets go
    // of its anchors, and this one issues its own.
    fn take_movable_from_another_table(
        &self,
        host: &Rc<SlotsHost>,
        retain_key: RetainKey,
        key: crate::slot::GroupKey,
    ) -> Option<crate::slot::DetachedSubtree> {
        if !key.is_movable() {
            return None;
        }
        let (source, mut subtree) = self
            .core
            .shared_state
            .take_retained_movable_elsewhere(host, retain_key)?;
        source
            .borrow_mut()
            .invalidate_detached_subtree_anchors(&subtree);
        if host.with_write_session(|slots| slots.retained_restore_ready(key, &mut subtree)) {
            return Some(subtree);
        }
        log::error!(
            "movable content {key:?} could not be taken over by the slot table that asked for it"
        );
        if let Err(error) = self.core.dispose_detached_subtree_in_host(host, subtree) {
            log::error!("disposing movable content that could not move failed: {error}");
        }
        None
    }

    // Whether the movable's content is attached to some parent that is not the
    // one composing, in this slot table or in another.
    fn movable_attached_elsewhere(
        &self,
        host: &Rc<SlotsHost>,
        key: crate::slot::GroupKey,
        lookup: MovableLookup,
    ) -> bool {
        match host.with_write_session(|slots| slots.movable_attachment(key)) {
            crate::slot::MovableAttachment::AttachedHere => false,
            crate::slot::MovableAttachment::AttachedElsewhereInHost => true,
            crate::slot::MovableAttachment::NotAttachedHere => {
                if lookup != MovableLookup::AnyHost {
                    return false;
                }
                let Some(id) = key.movable_id() else {
                    return false;
                };
                self.core
                    .shared_state
                    .host_holding_movable(id)
                    .is_some_and(|holder| !Rc::ptr_eq(&holder, host))
            }
        }
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl ComposerCore {
    pub(super) fn split_detached_child_movables(
        &self,
        slots_host: &SlotsHost,
        subtree: &mut crate::slot::DetachedSubtree,
        retention_mode: RetentionMode,
    ) -> Result<bool, NodeError> {
        let is_movable_root = subtree
            .root_key_checked()
            .is_some_and(crate::slot::GroupKey::is_movable);
        let nested_movables =
            if !is_movable_root && retention_mode == RetentionMode::DisposeWhenInactive {
                subtree.split_off_unowned_nested_movables()
            } else {
                subtree.split_off_nested_movables()
            };
        let mut iter = nested_movables.into_iter();
        while let Some(movable) = iter.next() {
            if let Err(err) = self.handle_detached_movable_in_host(slots_host, movable) {
                slots_host.push_pending_detached_routes(None, iter.collect());
                return Err(err);
            }
        }
        Ok(is_movable_root)
    }

    pub(super) fn handle_detached_movable_in_host(
        &self,
        host: &SlotsHost,
        subtree: crate::slot::DetachedSubtree,
    ) -> Result<(), NodeError> {
        if self.should_dispose_detached_movable(&subtree) {
            self.dispose_movable_subtree_in_host(host, subtree)
        } else {
            self.retain_detached_subtree_in_host(host, None, subtree)
        }
    }

    #[cold]
    #[inline(never)]
    fn should_dispose_detached_movable(&self, subtree: &crate::slot::DetachedSubtree) -> bool {
        let Some(id) = subtree
            .root_key_checked()
            .and_then(crate::slot::GroupKey::movable_id)
        else {
            return false;
        };
        if !self.shared_state.movable_owners.take_disposed_attached(id) {
            return false;
        }
        if self.shared_state.has_pending_movable(id) {
            self.shared_state
                .movable_owners
                .push_dropped(DroppedMovable {
                    id,
                    owner_host: None,
                });
            return false;
        }
        true
    }

    #[cold]
    #[inline(never)]
    pub(super) fn dispose_movable_subtree_in_host(
        &self,
        host: &SlotsHost,
        mut subtree: crate::slot::DetachedSubtree,
    ) -> Result<(), NodeError> {
        let mut iter = subtree.split_off_unowned_nested_movables().into_iter();
        while let Some(nested) = iter.next() {
            if let Err(err) = self.handle_detached_movable_in_host(host, nested) {
                host.push_pending_detached_routes(None, iter.collect());
                host.push_pending_detached_one(crate::slots_host::PendingDetachedSubtree::dispose(
                    subtree,
                ));
                return Err(err);
            }
        }
        self.dispose_detached_subtree_in_host(host, subtree)
    }
}
