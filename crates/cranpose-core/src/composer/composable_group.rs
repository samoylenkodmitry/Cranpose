use std::{cell::Cell, hash::Hash, rc::Rc};

use super::{
    GroupScopeEntry, PendingMovable, SlotHostPassGuard, below_group::BelowGroup, scope_frame,
};
use crate::{
    BodyRun, Composer, Key, NodeId, RecomposeOptions, RecomposeScope, RetentionMode, ScopeId,
    SlotsHost, explicit_group_key_seed, retention::RetainKey, slot::GroupStart,
};

/// A group a composable call opened; [`ComposableGroup::close`] ends it
/// after the call's body.
#[doc(hidden)]
pub struct ComposableGroup<'a> {
    composer: &'a Composer,
    // `None` borrows `&self.composer.core.slots` without cloning its `Rc`.
    host: Option<Rc<SlotsHost>>,
    // The group's scope when it opened with one; `None` for a group whose
    // body makes its scope when it first needs one.
    scope: Option<RecomposeScope>,
    pass: Option<SlotHostPassGuard>,
    runs_body: bool,
    below: BelowGroup,
    completed: bool,
    body: Cell<Body>,
}

/// Whether a composable call's parameters changed since its body last ran,
/// or its scope asks to recompose.
#[doc(hidden)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ParameterChange {
    /// Nothing the body reads as a parameter changed.
    Unchanged,
    /// A parameter changed or the scope asks to recompose.
    Changed,
}

impl From<bool> for ParameterChange {
    fn from(changed: bool) -> Self {
        if changed {
            Self::Changed
        } else {
            Self::Unchanged
        }
    }
}

// What a composable call does with its group's body.
#[derive(Clone, Copy)]
enum Body {
    Runs,
    // What the body composed last stays.
    Skipped,
    // The first body waits for a later frame, in pausable content.
    Paused,
}

impl ComposableGroup<'_> {
    /// Whether the group's body runs whatever its parameters: its scope asks
    /// to recompose, or the content around it runs every body.
    pub fn should_recompose(&self) -> bool {
        match &self.scope {
            Some(scope) => scope.should_recompose(),
            None => self.composer.deferred_scope_forced(),
        }
    }

    /// Registers `body` as the function that recomposes the group's scope,
    /// as [`Composer::set_recompose_fn`] does for the current scope: a plain
    /// function needs no box and no call shim.
    #[inline]
    pub fn set_recompose_fn(&self, body: fn(&Composer)) {
        match &self.scope {
            Some(scope) => scope.set_recompose_fn(body),
            None => self.composer.set_deferred_recompose_fn(body),
        }
    }

    // Whether the group composed before.
    fn has_composed_once(&self) -> bool {
        match &self.scope {
            Some(scope) => scope.has_composed_once(),
            None => self.composer.deferred_scope_composed_once(),
        }
    }

    /// Skips the group's body: what it composed last stays. The call
    /// composes nothing more in the group before closing it.
    pub fn skip(&self) {
        self.body.set(Body::Skipped);
    }

    /// Registers `recompose` as the function that recomposes the group's scope,
    /// as [`Self::set_recompose_fn`] does, and answers whether the call runs
    /// its body: `change` says whether a parameter changed or the scope asks
    /// to recompose. A body that does not run keeps what it composed
    /// last, or, for a group that opened in pausable content past the
    /// frame's budget, waits for a later frame. When the body does not run,
    /// the call composes nothing more in the group before closing it.
    /// Compose's `Composer.shouldExecute`.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub fn should_execute(&self, change: ParameterChange, recompose: fn(&Composer)) -> bool {
        self.set_recompose_fn(recompose);
        match self.body.get() {
            Body::Paused => false,
            _ if change == ParameterChange::Unchanged && self.has_composed_once() => {
                self.body.set(Body::Skipped);
                false
            }
            _ => true,
        }
    }

    #[inline]
    fn host(&self) -> &Rc<SlotsHost> {
        self.host.as_ref().unwrap_or(&self.composer.core.slots)
    }

    // Closes a group whose first body waits for a later frame: its scope has
    // not composed once and stays invalid until the body runs.
    #[cold]
    #[inline(never)]
    fn close_paused(&self, scope: &RecomposeScope) {
        scope.end_reads(BodyRun::Skipped);
        self.composer
            .close_group_in_active_pass(self.host(), Some(scope), None);
        self.composer.hold_paused(scope);
    }

    #[cold]
    #[inline(never)]
    fn finish_pass_on_drop(&self, pass: SlotHostPassGuard) {
        if self.completed
            && let Err(err) = self.composer.finish_slot_host_pass(&pass.host)
        {
            log::error!("slot host pass finalization failed: {err}");
            self.composer.latch_error(err);
        }
    }

    /// Ends the group after its body composed.
    #[inline]
    pub fn close(mut self) {
        if self.host.is_none() && self.scope.is_none() && self.pass.is_none() {
            let composer = self.composer;
            let below = self.below;
            let body = self.body.get();
            std::mem::forget(self);
            composer.close_deferred_root_group(body, below);
            return;
        }
        self.completed = true;
    }
}

impl Drop for ComposableGroup<'_> {
    fn drop(&mut self) {
        let body = self.body.get();
        let host = self.host();
        match (body, &self.scope) {
            (Body::Paused, Some(scope)) => self.close_paused(scope),
            _ => {
                // The scope the group opened with, or one its body made.
                let made_by_body = self
                    .scope
                    .is_none()
                    .then(|| self.composer.scope_made_by_body())
                    .flatten();
                let scope = self
                    .scope
                    .as_ref()
                    .or_else(|| made_by_body.as_ref().map(|(_, scope)| scope));
                if let Some(scope) = scope {
                    if self.completed {
                        scope.mark_composed_once();
                    }
                    let ran = matches!(body, Body::Runs) & self.completed & self.runs_body;
                    scope.end_reads(BodyRun::from(ran));
                }
                if matches!(body, Body::Skipped) {
                    self.composer
                        .close_skipped_group_in_active_pass(host, scope);
                } else {
                    let store = made_by_body.as_ref().map(|(group, scope)| {
                        scope.set_slots_host(host);
                        (*group, scope)
                    });
                    self.composer.close_group_in_active_pass(host, scope, store);
                }
            }
        }
        self.composer.leave_below(self.below);
        if let Some(pass) = self.pass.take() {
            self.finish_pass_on_drop(pass);
        }
    }
}

enum RetentionParent {
    Root,
    Scope(ScopeId),
    Deferred,
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl Composer {
    fn scope_for_started_group(
        &self,
        host: &SlotsHost,
        group: crate::slot::ActiveGroupId,
        scope: Option<RecomposeScope>,
    ) -> RecomposeScope {
        if let Some(scope) = scope {
            return scope;
        }
        let scope = RecomposeScope::new(self.runtime_handle());
        host.with_write_session(|slots| slots.set_group_scope(group, scope.clone()));
        if self.core.shared_state.pausing.is_holding() {
            self.hold_scope(&scope);
        }
        scope
    }

    fn retention_parent(&self) -> RetentionParent {
        match self.core.scope_stack.borrow().last() {
            None => RetentionParent::Root,
            Some(frame) => match frame.scope() {
                Some(scope) => RetentionParent::Scope(scope.id()),
                None => RetentionParent::Deferred,
            },
        }
    }

    fn begin_fresh_group(
        host: &Rc<SlotsHost>,
        seed: crate::slot::GroupKeySeed,
        parent_node: Option<NodeId>,
    ) -> GroupStart<crate::slot::ActiveGroupId> {
        host.with_group_write_session(|slots| {
            let key = slots.reserve_group_key(seed);
            slots.begin_group(key, None, parent_node)
        })
    }

    #[cold]
    #[inline(never)]
    fn start_group_with_retained(
        &self,
        host: &Rc<SlotsHost>,
        seed: crate::slot::GroupKeySeed,
        parent_node: Option<NodeId>,
    ) -> GroupStart<crate::slot::ActiveGroupId> {
        let parent_scope_id = match self.retention_parent() {
            RetentionParent::Root => None,
            RetentionParent::Scope(id) => Some(id),
            // A deferred parent has never held a scope id, so no retained
            // group can be keyed under it.
            RetentionParent::Deferred => return Self::begin_fresh_group(host, seed, parent_node),
        };
        let key = host.with_write_session(|slots| slots.reserve_group_key(seed));
        let retain_key = RetainKey::for_group(parent_scope_id, key);
        let staged = self.core.take_staged_retained(
            host,
            retain_key,
            key,
            crate::StagedRetainScope::SameHost,
        );
        let restored = staged
            .or_else(|| self.core.shared_state.take_retained(host, retain_key, key))
            .map(Box::new);
        host.with_group_write_session(|slots| slots.begin_group(key, restored, parent_node))
    }

    #[inline]
    fn start_group(
        &self,
        host: &Rc<SlotsHost>,
        seed: crate::slot::GroupKeySeed,
        parent_node: Option<NodeId>,
    ) -> GroupStart<crate::slot::ActiveGroupId> {
        if self.core.shared_state.retains_or_stages_any() {
            return self.start_group_with_retained(host, seed, parent_node);
        }
        Self::begin_fresh_group(host, seed, parent_node)
    }

    fn start_movable_group(
        &self,
        host: &Rc<SlotsHost>,
        id: Key,
        parent_node: Option<NodeId>,
        lookup: super::MovableLookup,
    ) -> (
        GroupStart<crate::slot::ActiveGroupId>,
        Option<crate::slot::GroupKey>,
    ) {
        let seed = crate::slot::GroupKeySeed::movable(id);
        if lookup == super::MovableLookup::FreshUnshown {
            return (Self::begin_fresh_group(host, seed, parent_node), None);
        }
        let key = host.with_write_session(|slots| slots.reserve_group_key(seed));
        let super::GroupEntry {
            key,
            restored,
            placeholder_for,
        } = self.resolve_movable_group_entry(host, key, lookup);
        let started =
            host.with_group_write_session(|slots| slots.begin_group(key, restored, parent_node));
        (started, placeholder_for)
    }

    // Opens a group; returns its scope, `None` for one whose body makes it
    // when it first needs one, and what it changes for what composes in it.
    #[inline(never)]
    fn open_group_in_active_pass(
        &self,
        host: &Rc<SlotsHost>,
        key: crate::slot::GroupKeySeed,
    ) -> (Option<RecomposeScope>, BelowGroup) {
        let options = self.core.pending_scope_options.take().unwrap_or_default();
        let parent_node = self.current_parent_hint();
        let GroupStart {
            group,
            anchor,
            scope,
            kind,
        } = self.start_group(host, key, parent_node);
        if scope.is_none()
            && !key.exact
            && scope_frame::may_defer(options, kind)
            && self.defers_scopes_here()
        {
            self.push_deferred_scope((group, anchor), kind, parent_node);
            let below = BelowGroup::of(kind);
            self.enter_below(below);
            return (None, below);
        }
        let scope_ref = self.scope_for_started_group(host, group, scope);
        let below = self.enter_group_scope(
            &scope_ref,
            &GroupScopeEntry {
                options,
                start_kind: kind,
                host,
                group,
                parent_hint: parent_node,
            },
        );
        (Some(scope_ref), below)
    }

    #[inline(never)]
    fn open_movable_group_in_active_pass(
        &self,
        host: &Rc<SlotsHost>,
        id: Key,
        lookup: super::MovableLookup,
    ) -> (Option<RecomposeScope>, bool, BelowGroup) {
        let options = self.core.pending_scope_options.take().unwrap_or_default();
        let parent_node = self.current_parent_hint();
        let (
            GroupStart {
                group,
                anchor,
                scope,
                kind,
            },
            placeholder_for,
        ) = self.start_movable_group(host, id, parent_node, lookup);
        let scope_ref = self.scope_for_started_group(host, group, scope);
        if let Some(movable_key) = placeholder_for {
            let parent_scope = {
                let mut stack = self.scope_stack();
                let top = stack.len().checked_sub(1);
                top.map(|top| self.frame_scope(&mut stack, top).downgrade())
            };
            self.core.shared_state.record_pending_movable(
                host,
                PendingMovable {
                    key: movable_key,
                    placeholder: anchor,
                    parent_scope,
                    woken: false,
                },
            );
        }
        let below = self.enter_group_scope(
            &scope_ref,
            &GroupScopeEntry {
                options,
                start_kind: kind,
                host,
                group,
                parent_hint: parent_node,
            },
        );
        (Some(scope_ref), placeholder_for.is_none(), below)
    }

    // Closes a group whose body ran: `store` is the scope its body made,
    // which goes into the group's record.
    #[inline(never)]
    fn close_group_in_active_pass(
        &self,
        host: &Rc<SlotsHost>,
        scope: Option<&RecomposeScope>,
        store: Option<(crate::slot::ActiveGroupId, &RecomposeScope)>,
    ) {
        let result = host.with_group_write_session(|slots| {
            let result = slots.finish_group_body_changes();
            if let Some((group, made)) = store {
                slots.set_group_scope(group, made.clone());
            }
            slots.end_group();
            result
        });
        self.close_finished_group(host, scope, result);
        self.settle_closed_group(scope);
    }

    // Closes a group whose body was skipped, in one slot session: its root
    // nodes stay attached where they were.
    #[inline(never)]
    fn close_skipped_group_in_active_pass(
        &self,
        host: &Rc<SlotsHost>,
        scope: Option<&RecomposeScope>,
    ) {
        // Attaching a node reaches the parent stack and the applier, never
        // the slot table the session holds.
        host.with_group_write_session(|slots| {
            slots.skip_and_end_group(|id| self.attach_to_parent(id));
        });
        self.pop_closed_scope();
        self.settle_closed_group(scope);
    }

    fn settle_closed_group(&self, scope: Option<&RecomposeScope>) {
        if let Some(scope) = scope {
            scope.mark_recomposed();
        }
        self.maybe_flush_large_commands();
    }

    #[inline(never)]
    fn close_deferred_root_group(&self, body: Body, below: BelowGroup) {
        let host = &self.core.slots;
        let made_by_body = self.scope_made_by_body();
        if made_by_body.is_none() && !matches!(body, Body::Skipped) {
            let result = host.with_group_write_session(|slots| {
                let result = slots.finish_group_body_changes();
                slots.end_group();
                result
            });
            self.close_finished_group(host, None, result);
            self.maybe_flush_large_commands();
            self.leave_below(below);
            return;
        }
        self.close_deferred_root_group_slow(body, below, made_by_body);
    }

    #[cold]
    #[inline(never)]
    fn close_deferred_root_group_slow(
        &self,
        body: Body,
        below: BelowGroup,
        made_by_body: Option<(crate::slot::ActiveGroupId, RecomposeScope)>,
    ) {
        let host = &self.core.slots;
        let scope = made_by_body.as_ref().map(|(_, scope)| scope);
        if let Some(scope) = scope {
            scope.mark_composed_once();
            scope.end_reads(BodyRun::from(matches!(body, Body::Runs)));
        }
        if matches!(body, Body::Skipped) {
            self.close_skipped_group_in_active_pass(host, scope);
        } else {
            let store = made_by_body.as_ref().map(|(group, scope)| {
                scope.set_slots_host(host);
                (*group, scope)
            });
            self.close_group_in_active_pass(host, scope, store);
        }
        self.leave_below(below);
    }

    #[inline]
    fn acquire_pass_host(&self) -> (Option<Rc<SlotsHost>>, Option<SlotHostPassGuard>) {
        if !self.core.slot_hosts.has_stacked() && self.core.slots.has_active_pass() {
            return (None, None);
        }
        self.acquire_pass_host_slow()
    }

    #[cold]
    #[inline(never)]
    fn acquire_pass_host_slow(&self) -> (Option<Rc<SlotsHost>>, Option<SlotHostPassGuard>) {
        let host = self.active_slots_host();
        if host.has_active_pass() {
            (Some(host), None)
        } else {
            drop(host);
            self.start_pass_for_active_host()
        }
    }

    #[cold]
    #[inline(never)]
    fn start_pass_for_active_host(&self) -> (Option<Rc<SlotsHost>>, Option<SlotHostPassGuard>) {
        let host = self.active_slots_host();
        let pass = self.begin_slot_host_pass(&host, crate::slot::SlotPassMode::Compose);
        (Some(self.active_slots_host()), Some(pass))
    }

    #[inline]
    fn finish_open_group(
        &self,
        host: Option<Rc<SlotsHost>>,
        pass: Option<SlotHostPassGuard>,
        scope: Option<RecomposeScope>,
        runs_body: bool,
        below: BelowGroup,
    ) -> ComposableGroup<'_> {
        if let Some(scope) = &scope {
            scope.begin_reads();
        }
        ComposableGroup {
            composer: self,
            host,
            scope,
            pass,
            runs_body,
            below,
            completed: false,
            body: Cell::new(Body::Runs),
        }
    }

    #[inline(never)]
    fn open_group(&self, key: crate::slot::GroupKeySeed) -> ComposableGroup<'_> {
        let (host, pass) = self.acquire_pass_host();
        let host_ref = host.as_ref().unwrap_or(&self.core.slots);
        let (scope, below) = self.open_group_in_active_pass(host_ref, key);
        self.finish_open_group(host, pass, scope, true, below)
    }

    fn open_movable_group(&self, id: Key, lookup: super::MovableLookup) -> ComposableGroup<'_> {
        super::movable::enable_movable_hooks();
        let (host, pass) = self.acquire_pass_host();
        let host_ref = host.as_ref().unwrap_or(&self.core.slots);
        let (scope, runs_body, below) =
            self.open_movable_group_in_active_pass(host_ref, id, lookup);
        self.finish_open_group(host, pass, scope, runs_body, below)
    }

    #[doc(hidden)]
    pub fn __open_composable_group(&self, key: Key) -> ComposableGroup<'_> {
        // A composable that returns a value invalidates its caller's scope
        // when a recomposition of its own returns another one.
        self.current_recompose_scope();
        self.open_group(crate::slot::GroupKeySeed::unkeyed(key))
    }

    // Opens the group of a composable that returns nothing: in pausable
    // content past the frame's budget, its first body waits.
    #[doc(hidden)]
    pub fn __open_pausable_group(&self, key: Key) -> ComposableGroup<'_> {
        let group = self.open_group(crate::slot::GroupKeySeed::unkeyed(key));
        if self.core.shared_state.pausing.is_holding()
            && let Some(scope) = &group.scope
            && self.pauses_first_body(scope)
        {
            group.body.set(Body::Paused);
        }
        group
    }

    pub(crate) fn with_group_seed<R>(
        &self,
        key: crate::slot::GroupKeySeed,
        f: impl FnOnce(&Self) -> R,
    ) -> R {
        let group = self.open_group(key);
        debug_assert!(group.runs_body, "only movable content waits for a body");
        let result = f(self);
        group.close();
        result
    }

    pub(crate) fn with_movable_group(
        &self,
        id: Key,
        lookup: super::MovableLookup,
        f: impl FnOnce(&Self),
    ) {
        let group = self.open_movable_group(id, lookup);
        if group.runs_body {
            f(self);
        }
        group.close();
    }

    /// Runs `f` in a group identified by `key`. Slots and nodes that `f` creates belong to the
    /// group.
    pub fn with_group<R>(&self, key: Key, f: impl FnOnce(&Self) -> R) -> R {
        self.with_group_seed(crate::slot::GroupKeySeed::unkeyed(key), f)
    }

    /// Runs `f` in a group identified by `key` that is retained when it leaves the composition,
    /// with the recompose `options` applied to its scope. A retained group returns with its state
    /// and nodes when `key` is composed again.
    pub fn cranpose_with_reuse<R>(
        &self,
        key: Key,
        mut options: RecomposeOptions,
        f: impl FnOnce(&Self) -> R,
    ) -> R {
        options.retention = RetentionMode::RetainWhenInactive;
        self.core.pending_scope_options.set(Some(options));
        self.with_group(key, f)
    }

    /// Runs `f` in a group identified by the hash of `key`, so state and nodes follow the key when
    /// siblings move. Compose's `key`.
    #[track_caller]
    pub fn with_key<K: Hash, R>(&self, key: &K, f: impl FnOnce(&Self) -> R) -> R {
        let seed = explicit_group_key_seed(key, std::panic::Location::caller());
        self.with_group_seed(seed, f)
    }
}
