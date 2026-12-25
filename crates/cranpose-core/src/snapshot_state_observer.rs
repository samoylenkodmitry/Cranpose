use std::{
    any::{Any, TypeId},
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::{Rc, Weak},
};

use smallvec::SmallVec;

use crate::{
    collections::map::HashMap,
    hash::default as default_hash,
    snapshot_v2::{ReadObserver, ReadPasses, register_apply_observer},
    state::{ObjectId, StateObject},
};

mod observed_ids;
use observed_ids::{MAX_OBSERVED_STATES, ObservedIds, ReadObservationTargets};

type Executor = dyn Fn(Rc<dyn Fn() + 'static>) + 'static;

trait ScopeChangedCallback: Fn(&dyn Any) + Any {}

impl<F: Fn(&dyn Any) + Any> ScopeChangedCallback for F {}

/// Observer that records state object reads performed inside a given scope and
/// notifies the caller when any of the observed objects change.
///
/// This is a pragmatic Rust translation of Jetpack Compose's
/// `SnapshotStateObserver`. The implementation focuses on the core behaviour
/// needed by the Cranpose runtime:
/// - Tracking state object reads per logical scope.
/// - Reacting to snapshot apply notifications.
/// - Scheduling invalidation callbacks via the supplied executor.
///
/// Advanced features from the Kotlin version (derived state tracking, change
/// coalescing, queue minimisation) are deferred
#[derive(Clone)]
pub struct SnapshotStateObserver {
    inner: Rc<SnapshotStateObserverInner>,
}

/// Sizes of a state observer's tables, for leak and memory checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SnapshotStateObserverDebugStats {
    /// Number of scopes with recorded observations.
    pub scopes_len: usize,
    /// Capacity reserved for the scope tables.
    pub scopes_cap: usize,
    /// Number of scopes that recorded no state reads.
    pub stateless_scope_count: usize,
    /// Number of observed states, counted once for each scope that read them.
    pub observed_state_count: usize,
    /// Capacity reserved for the observed states of all scopes.
    pub observed_state_capacity: usize,
}

impl SnapshotStateObserver {
    /// Create a new observer that schedules callbacks using `on_changed_executor`.
    /// The executor runs the task it is given, now or later; the observer
    /// keeps that task and hands it over again, so scheduling it allocates
    /// nothing.
    pub fn new(on_changed_executor: impl Fn(Rc<dyn Fn() + 'static>) + 'static) -> Self {
        Self {
            inner: Rc::new_cyclic(|weak| {
                SnapshotStateObserverInner::new(Rc::new(on_changed_executor), Weak::clone(weak))
            }),
        }
    }

    /// Observe state object reads performed while executing `block`.
    ///
    /// Subsequent calls to `observe_reads` replace any previously recorded
    /// observations for the provided `scope`. When one of the observed objects
    /// mutates, `on_value_changed_for_scope` will be invoked on the executor.
    pub fn observe_reads<T, R>(
        &self,
        scope: T,
        on_value_changed_for_scope: impl Fn(&T) + 'static,
        block: impl FnOnce() -> R,
    ) -> R
    where
        T: Any + Clone + Eq + Hash + 'static,
    {
        self.inner
            .observe_reads(scope, on_value_changed_for_scope, block)
    }

    /// Temporarily pause read observation while executing `block`.
    pub fn with_no_observations<R>(&self, block: impl FnOnce() -> R) -> R {
        self.inner.with_no_observations(block)
    }

    /// Remove any recorded reads for `scope`.
    pub fn clear<T>(&self, scope: &T)
    where
        T: Any + Eq + Hash + 'static,
    {
        self.inner.clear(scope);
    }

    /// Remove the recorded reads of the scopes that hash as `like` does and
    /// satisfy `predicate`.
    ///
    /// A scope type whose `Hash` covers one part of it, its owner for example,
    /// gives up all scopes of that part in one lookup. [`Self::clear_if`] walks
    /// every scope.
    pub fn clear_like<T>(&self, like: &T, predicate: impl Fn(&T) -> bool)
    where
        T: Any + Hash + 'static,
    {
        self.inner.clear_like(like, predicate);
    }

    /// Remove recorded reads for scopes that satisfy `predicate`.
    pub fn clear_if(&self, predicate: impl Fn(&dyn Any) -> bool) {
        self.inner.clear_if(&predicate);
    }

    /// Remove all recorded observations.
    pub fn clear_all(&self) {
        self.inner.clear_all();
    }

    /// Begin listening for snapshot apply notifications.
    pub fn start(&self) {
        let weak = Rc::downgrade(&self.inner);
        self.inner.start(weak);
    }

    /// Stop listening for snapshot apply notifications.
    pub fn stop(&self) {
        self.inner.stop();
    }

    /// Returns the sizes of the observer's tables, for leak and memory checks.
    pub fn debug_stats(&self) -> SnapshotStateObserverDebugStats {
        self.inner.debug_stats()
    }

    #[cfg(test)]
    pub(crate) fn notify_changes(&self, modified: &[Rc<dyn StateObject>]) {
        self.inner.handle_apply(modified);
    }
}

struct SnapshotStateObserverInner {
    executor: Rc<Executor>,
    owned_scopes: RefCell<HashMap<OwnedScopeIndexKey, OwnedScopeBucket>>,
    observed_to_scopes: RefCell<HashMap<ObjectId, ObservedScopeBucket>>,
    read_targets: Rc<ReadObservationTargets>,
    read_dispatcher: ReadObserver,
    passes: ReadPasses,
    apply_handle: RefCell<Option<crate::snapshot_v2::ObserverHandle>>,
    // The scopes whose states changed, which the flush task notifies, and
    // that task, with whether it is queued.
    pending: RefCell<Vec<Rc<RefCell<ScopeEntry>>>>,
    flush: Rc<dyn Fn() + 'static>,
    flush_queued: Cell<bool>,
    next_entry_id: Cell<usize>,
    /// One `Rc` per type of callback that captures nothing: see
    /// [`SnapshotStateObserverInner::capture_free_callback`].
    capture_free_callbacks: RefCell<CaptureFreeCallbacks>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct OwnedScopeIndexKey {
    type_id: TypeId,
    value_hash: u64,
}

type ScopeEntryRef = Rc<RefCell<ScopeEntry>>;
type ObservedScope = (usize, ScopeEntryRef);
type OwnedScopeBucket = SmallVec<[ScopeEntryRef; 1]>;
type ObservedScopeBucket = SmallVec<[ObservedScope; 2]>;

/// The shared `Rc` of each type of callback that captures nothing.
type CaptureFreeCallbacks = SmallVec<[(TypeId, Rc<dyn ScopeChangedCallback>); 2]>;

fn owned_scope_index_key<T>(scope: &T) -> OwnedScopeIndexKey
where
    T: Any + Hash + 'static,
{
    let mut hasher = default_hash::new();
    scope.hash(&mut hasher);
    OwnedScopeIndexKey {
        type_id: TypeId::of::<T>(),
        value_hash: hasher.finish(),
    }
}

impl SnapshotStateObserverInner {
    const MIN_RETAINED_SCOPE_CAPACITY: usize = 256;

    // One body for every executor, so one copy of what each read of a state
    // runs.
    fn new(executor: Rc<Executor>, weak_self: Weak<Self>) -> Self {
        let read_targets = Rc::new(ReadObservationTargets::default());
        let dispatcher_targets = Rc::clone(&read_targets);
        let read_dispatcher: ReadObserver = Rc::new(move |state| {
            dispatcher_targets.record_read(state);
        });

        Self {
            executor,
            owned_scopes: RefCell::new(HashMap::default()),
            observed_to_scopes: RefCell::new(HashMap::default()),
            read_targets,
            read_dispatcher,
            passes: ReadPasses::default(),
            apply_handle: RefCell::new(None),
            pending: RefCell::new(Vec::new()),
            flush: Rc::new(move || {
                if let Some(inner) = weak_self.upgrade() {
                    inner.notify_pending();
                }
            }),
            flush_queued: Cell::new(false),
            next_entry_id: Cell::new(0),
            capture_free_callbacks: RefCell::new(SmallVec::new()),
        }
    }

    fn observe_reads<T, R>(
        &self,
        scope: T,
        on_value_changed_for_scope: impl Fn(&T) + 'static,
        block: impl FnOnce() -> R,
    ) -> R
    where
        T: Any + Clone + Eq + Hash + 'static,
    {
        let scope_key = owned_scope_index_key(&scope);
        let existing_entry = self.find_scope_entry_by_key(scope_key, &scope);
        let mut callback = Some(move |scope_any: &dyn Any| {
            if let Some(typed) = scope_any.downcast_ref::<T>() {
                on_value_changed_for_scope(typed);
            }
        });
        if let Some(entry) = existing_entry.as_ref() {
            let cb = callback
                .take()
                .expect("existing-entry callback must be present before block");
            self.prepare_existing_entry(entry, &scope, cb);
        }

        let prev_depth = self.read_targets.begin();
        struct ActiveObservationGuard<'a> {
            targets: &'a ReadObservationTargets,
            prev_depth: usize,
            clear_on_drop: bool,
        }
        impl Drop for ActiveObservationGuard<'_> {
            fn drop(&mut self) {
                self.targets.depth.set(self.prev_depth);
                if self.clear_on_drop {
                    self.targets.clear_slot(self.prev_depth);
                }
            }
        }
        let mut guard = ActiveObservationGuard {
            targets: &self.read_targets,
            prev_depth,
            clear_on_drop: true,
        };

        let result = self.passes.run(&self.read_dispatcher, block);

        if let Some(entry) = existing_entry.as_ref() {
            self.finish_existing_observation(prev_depth, scope_key, entry);
        } else if let Some(cb) = callback
            && !self.read_targets.is_slot_empty(prev_depth)
        {
            let on_changed = if size_of_val(&cb) == 0 {
                self.capture_free_callback(cb)
            } else {
                Rc::new(cb)
            };
            self.insert_observed_entry(prev_depth, scope_key, Box::new(scope), on_changed);
        }

        guard.clear_on_drop = false;
        drop(guard);
        self.passes.tell_writes();
        result
    }

    fn prepare_existing_entry<T, C>(&self, entry: &Rc<RefCell<ScopeEntry>>, scope: &T, callback: C)
    where
        T: Any + Clone + 'static,
        C: Fn(&dyn Any) + 'static,
    {
        let same = entry
            .borrow_mut()
            .update_scope_if_same_callback::<T, C>(scope);
        if size_of_val(&callback) == 0 {
            if !same {
                let shared = self.capture_free_callback(callback);
                let old = std::mem::replace(&mut entry.borrow_mut().on_changed, shared);
                drop(old);
            }
            return;
        }
        let updated = entry
            .borrow_mut()
            .update_scope_reusing_callback(scope, callback);
        match updated {
            Ok(old_value) => drop(old_value),
            Err(callback) => {
                let fresh: Rc<dyn ScopeChangedCallback> = Rc::new(callback);
                let old = std::mem::replace(&mut entry.borrow_mut().on_changed, fresh);
                drop(old);
            }
        }
    }

    #[inline(never)]
    fn finish_existing_observation(
        &self,
        prev_depth: usize,
        scope_key: OwnedScopeIndexKey,
        entry: &Rc<RefCell<ScopeEntry>>,
    ) {
        if self.read_targets.is_slot_empty(prev_depth) {
            let removed = self.remove_scope_entry_by_ptr(scope_key, entry);
            if let Some(removed) = removed {
                self.unregister_entry(&removed);
                drop(removed);
            } else {
                self.unregister_entry(entry);
            }
            return;
        }
        if prev_depth == 0 {
            self.replace_observed_ids(entry, &mut self.read_targets.root.borrow_mut());
        } else {
            let slot = self.read_targets.nested_slot(prev_depth);
            self.replace_observed_ids(entry, &mut slot.borrow_mut());
        }
    }

    #[inline(never)]
    fn insert_observed_entry(
        &self,
        prev_depth: usize,
        scope_key: OwnedScopeIndexKey,
        scope: Box<dyn Any>,
        on_changed: Rc<dyn ScopeChangedCallback>,
    ) {
        let observed = self.read_targets.take_slot(prev_depth);
        let entry_id = self.next_entry_id.get();
        self.next_entry_id.set(entry_id.wrapping_add(1));
        let entry = Rc::new(RefCell::new(ScopeEntry::with_observed(
            entry_id, scope, on_changed, observed,
        )));
        self.owned_scopes
            .borrow_mut()
            .entry(scope_key)
            .or_default()
            .push(Rc::clone(&entry));
        self.register_observed_ids(entry_id, &entry, &entry.borrow().observed);
    }

    fn with_no_observations<R>(&self, block: impl FnOnce() -> R) -> R {
        self.read_targets
            .pause_count
            .set(self.read_targets.pause_count.get() + 1);
        let result = block();
        self.read_targets
            .pause_count
            .set(self.read_targets.pause_count.get().saturating_sub(1));
        result
    }

    fn clear<T>(&self, scope: &T)
    where
        T: Any + Eq + Hash + 'static,
    {
        self.clear_like(scope, |held| held == scope);
    }

    fn clear_like<T>(&self, like: &T, predicate: impl Fn(&T) -> bool)
    where
        T: Any + Hash + 'static,
    {
        for entry in self.remove_scopes_like(like, predicate) {
            self.unregister_entry(&entry);
        }
    }

    // One body for every predicate: removals are rare, and a copy for each
    // caller costs 3 KB of flash on the ESP32.
    fn clear_if(&self, predicate: &dyn Fn(&dyn Any) -> bool) {
        let removed = self.partition_scopes(|entry| predicate(entry.scope.as_ref()));
        for entry in removed {
            self.unregister_entry(&entry);
        }
    }

    fn clear_all(&self) {
        let owned = std::mem::take(&mut *self.owned_scopes.borrow_mut());
        let observed = std::mem::take(&mut *self.observed_to_scopes.borrow_mut());
        let pending = std::mem::take(&mut *self.pending.borrow_mut());
        drop((owned, observed, pending));
    }

    fn start(&self, weak_self: Weak<Self>) {
        if self.apply_handle.borrow().is_some() {
            return;
        }

        let handle = register_apply_observer(Rc::new(move |modified, _snapshot_id| {
            if let Some(inner) = weak_self.upgrade() {
                inner.handle_apply(modified);
            }
        }));
        self.apply_handle.replace(Some(handle));
    }

    fn stop(&self) {
        if let Some(handle) = self.apply_handle.borrow_mut().take() {
            drop(handle);
        }
    }

    /// The `Rc` of a callback that captures nothing. Every closure of such a
    /// type does the same thing, so one `Rc` serves all its scopes instead
    /// of one each.
    fn capture_free_callback<F: Fn(&dyn Any) + 'static>(
        &self,
        callback: F,
    ) -> Rc<dyn ScopeChangedCallback> {
        let type_id = TypeId::of::<F>();
        let mut shared = self.capture_free_callbacks.borrow_mut();
        if let Some((_, callback)) = shared.iter().find(|(id, _)| *id == type_id) {
            return Rc::clone(callback);
        }
        let callback: Rc<dyn ScopeChangedCallback> = Rc::new(callback);
        shared.push((type_id, Rc::clone(&callback)));
        callback
    }

    fn find_scope_entry_by_key<T>(
        &self,
        key: OwnedScopeIndexKey,
        scope: &T,
    ) -> Option<Rc<RefCell<ScopeEntry>>>
    where
        T: Any + Eq + Hash + 'static,
    {
        self.owned_scopes.borrow().get(&key).and_then(|bucket| {
            bucket
                .iter()
                .find(|entry| entry.borrow().matches_scope(scope))
                .cloned()
        })
    }

    #[cfg(test)]
    fn find_scope_entry<T>(&self, scope: &T) -> Option<Rc<RefCell<ScopeEntry>>>
    where
        T: Any + Eq + Hash + 'static,
    {
        self.find_scope_entry_by_key(owned_scope_index_key(scope), scope)
    }

    fn remove_scope_entry_by_ptr(
        &self,
        key: OwnedScopeIndexKey,
        target: &Rc<RefCell<ScopeEntry>>,
    ) -> Option<Rc<RefCell<ScopeEntry>>> {
        let mut owned_scopes = self.owned_scopes.borrow_mut();
        let bucket = owned_scopes.get_mut(&key)?;
        let pos = bucket.iter().position(|entry| Rc::ptr_eq(entry, target))?;
        let removed = bucket.swap_remove(pos);
        if bucket.is_empty() {
            owned_scopes.remove(&key);
        }
        shrink_map_if_sparse(&mut owned_scopes, Self::MIN_RETAINED_SCOPE_CAPACITY);
        Some(removed)
    }

    fn remove_scopes_like<T>(
        &self,
        like: &T,
        predicate: impl Fn(&T) -> bool,
    ) -> SmallVec<[Rc<RefCell<ScopeEntry>>; 4]>
    where
        T: Any + Hash + 'static,
    {
        let mut removed = SmallVec::new();
        let mut owned_scopes = self.owned_scopes.borrow_mut();
        if owned_scopes.is_empty() {
            return removed;
        }
        let key = owned_scope_index_key(like);
        let Some(bucket) = owned_scopes.get_mut(&key) else {
            return removed;
        };
        take_matching(bucket, &mut removed, |entry| {
            entry.scope.downcast_ref::<T>().is_some_and(&predicate)
        });
        if bucket.is_empty() {
            owned_scopes.remove(&key);
        }
        shrink_map_if_sparse(&mut owned_scopes, Self::MIN_RETAINED_SCOPE_CAPACITY);
        removed
    }

    fn partition_scopes(
        &self,
        should_remove: impl Fn(&ScopeEntry) -> bool,
    ) -> Vec<Rc<RefCell<ScopeEntry>>> {
        let mut owned_scopes = self.owned_scopes.borrow_mut();
        let mut removed = Vec::new();
        owned_scopes.retain(|_, bucket| {
            take_matching(bucket, &mut removed, &should_remove);
            !bucket.is_empty()
        });
        shrink_map_if_sparse(&mut owned_scopes, Self::MIN_RETAINED_SCOPE_CAPACITY);
        removed
    }

    fn debug_stats(&self) -> SnapshotStateObserverDebugStats {
        let owned_scopes = self.owned_scopes.borrow();
        let mut scopes_len = 0;
        let mut owned_bucket_cap = 0;
        let mut observed_state_count = 0;
        let mut observed_state_capacity = 0;
        let mut stateless_scope_count = 0;

        for bucket in owned_scopes.values() {
            owned_bucket_cap += bucket.capacity();
            scopes_len += bucket.len();
            for entry in bucket {
                let entry = entry.borrow();
                observed_state_count += entry.observed.len();
                observed_state_capacity += entry.observed.capacity();
                stateless_scope_count += usize::from(entry.observed.is_empty());
            }
        }

        SnapshotStateObserverDebugStats {
            scopes_len,
            scopes_cap: owned_scopes.capacity() + owned_bucket_cap,
            stateless_scope_count,
            observed_state_count,
            observed_state_capacity,
        }
    }

    fn handle_apply(&self, modified: &[Rc<dyn StateObject>]) {
        if let [state] = modified {
            let should_flush = {
                let observed_to_scopes = self.observed_to_scopes.borrow();
                let Some(scopes) = observed_to_scopes.get(&state.object_id()) else {
                    return;
                };
                if scopes.is_empty() {
                    return;
                }
                let mut pending = self.pending.borrow_mut();
                pending.reserve(scopes.len());
                for (_, entry) in scopes {
                    pending.push(Rc::clone(entry));
                }
                !pending.is_empty() && !self.flush_queued.get()
            };
            if should_flush {
                self.flush_queued.set(true);
                (self.executor)(Rc::clone(&self.flush));
            }
            return;
        }
        if modified.is_empty() {
            return;
        }
        self.handle_apply_many(modified);
    }

    #[cold]
    #[inline(never)]
    fn handle_apply_many(&self, modified: &[Rc<dyn StateObject>]) {
        let should_flush = {
            let observed_to_scopes = self.observed_to_scopes.borrow();
            let mut first_scopes: Option<&[ObservedScope]> = None;
            let mut merged: Vec<ObservedScope> = Vec::new();
            let mut scratch: Vec<ObservedScope> = Vec::new();
            for state in modified {
                let Some(scopes) = observed_to_scopes.get(&state.object_id()) else {
                    continue;
                };
                if scopes.is_empty() {
                    continue;
                }
                if merged.is_empty() {
                    let Some(first) = first_scopes.take() else {
                        first_scopes = Some(scopes.as_slice());
                        continue;
                    };
                    merged.reserve(first.len() + scopes.len());
                    for (id, entry) in first {
                        merged.push((*id, Rc::clone(entry)));
                    }
                }
                merge_sorted_scopes(&mut merged, &mut scratch, scopes);
            }
            let mut pending = self.pending.borrow_mut();
            if let Some(first) = first_scopes {
                pending.reserve(first.len());
                for (_, entry) in first {
                    pending.push(Rc::clone(entry));
                }
            } else if !merged.is_empty() {
                pending.reserve(merged.len());
                for (_, entry) in merged {
                    pending.push(entry);
                }
            }
            !pending.is_empty() && !self.flush_queued.get()
        };
        if should_flush {
            // One task notifies every scope in turn, as one task a scope would.
            self.flush_queued.set(true);
            (self.executor)(Rc::clone(&self.flush));
        }
    }

    // Notifies the scopes whose states changed since the flush task was
    // queued. The list keeps its storage for the next change.
    fn notify_pending(&self) {
        self.flush_queued.set(false);
        let mut batch = std::mem::take(&mut *self.pending.borrow_mut());
        for entry in batch.drain(..) {
            if let Ok(entry) = entry.try_borrow() {
                entry.notify();
            }
        }
        let mut pending = self.pending.borrow_mut();
        if pending.is_empty() {
            *pending = batch;
        }
    }

    fn replace_observed_ids(&self, entry: &Rc<RefCell<ScopeEntry>>, collected: &mut ObservedIds) {
        let (entry_id, previous) = {
            let mut entry_mut = entry.borrow_mut();
            if entry_mut.observed.same_ids(collected) {
                entry_mut.observed.take_leases(collected);
                collected.clear();
                return;
            }
            let entry_id = entry_mut.id;
            let previous = std::mem::replace(&mut entry_mut.observed, collected.take_sized());
            (entry_id, previous)
        };
        self.unregister_observed_ids(entry_id, &previous);
        drop(previous);
        self.register_observed_ids(entry_id, entry, &entry.borrow().observed);
    }

    fn register_observed_ids(
        &self,
        entry_id: usize,
        entry: &Rc<RefCell<ScopeEntry>>,
        observed: &ObservedIds,
    ) {
        let mut observed_to_scopes = self.observed_to_scopes.borrow_mut();
        for state_id in observed.iter() {
            let scopes = observed_to_scopes.entry(state_id).or_default();
            insert_sorted_scope(scopes, entry_id, entry);
        }
    }

    fn unregister_observed_ids(&self, entry_id: usize, observed: &ObservedIds) {
        let mut detached = SmallVec::<[Rc<RefCell<ScopeEntry>>; MAX_OBSERVED_STATES]>::new();
        {
            let mut observed_to_scopes = self.observed_to_scopes.borrow_mut();
            let mut emptied = SmallVec::<[ObjectId; MAX_OBSERVED_STATES]>::new();
            for state_id in observed.iter() {
                if let Some(scopes) = observed_to_scopes.get_mut(&state_id) {
                    if let Ok(pos) = scopes.binary_search_by_key(&entry_id, |(id, _)| *id) {
                        detached.push(scopes.remove(pos).1);
                    }
                    if scopes.is_empty() {
                        emptied.push(state_id);
                    }
                }
            }
            for state_id in emptied {
                observed_to_scopes.remove(&state_id);
            }
            shrink_map_if_sparse(&mut observed_to_scopes, Self::MIN_RETAINED_SCOPE_CAPACITY);
        }
        drop(detached);
    }

    fn unregister_entry(&self, entry: &Rc<RefCell<ScopeEntry>>) {
        let (entry_id, observed) = {
            let mut entry_mut = entry.borrow_mut();
            let observed = std::mem::replace(&mut entry_mut.observed, ObservedIds::new());
            (entry_mut.id, observed)
        };
        self.unregister_observed_ids(entry_id, &observed);
        drop(observed);
    }
}

fn merge_sorted_scopes(
    merged: &mut Vec<ObservedScope>,
    scratch: &mut Vec<ObservedScope>,
    incoming: &[ObservedScope],
) {
    scratch.clear();
    scratch.reserve(merged.len() + incoming.len());
    let mut right = 0;
    for (left_id, left_entry) in merged.drain(..) {
        while right < incoming.len() && incoming[right].0 < left_id {
            let (id, entry) = &incoming[right];
            scratch.push((*id, Rc::clone(entry)));
            right += 1;
        }
        if right < incoming.len() && incoming[right].0 == left_id {
            right += 1;
        }
        scratch.push((left_id, left_entry));
    }
    for (id, entry) in &incoming[right..] {
        scratch.push((*id, Rc::clone(entry)));
    }
    std::mem::swap(merged, scratch);
}

fn insert_sorted_scope(
    scopes: &mut ObservedScopeBucket,
    entry_id: usize,
    entry: &Rc<RefCell<ScopeEntry>>,
) {
    if scopes.last().is_none_or(|(id, _)| *id < entry_id) {
        scopes.push((entry_id, Rc::clone(entry)));
        return;
    }
    if let Err(pos) = scopes.binary_search_by_key(&entry_id, |(id, _)| *id) {
        scopes.insert(pos, (entry_id, Rc::clone(entry)));
    }
}

// Moves the scopes of `bucket` that `should_remove` picks to `removed`.
fn take_matching(
    bucket: &mut OwnedScopeBucket,
    removed: &mut impl Extend<Rc<RefCell<ScopeEntry>>>,
    should_remove: impl Fn(&ScopeEntry) -> bool,
) {
    let mut index = 0;
    while index < bucket.len() {
        let remove = should_remove(&bucket[index].borrow());
        if remove {
            removed.extend([bucket.swap_remove(index)]);
        } else {
            index += 1;
        }
    }
}

fn shrink_map_if_sparse<K, V>(map: &mut HashMap<K, V>, min_retained_capacity: usize)
where
    K: Eq + Hash,
{
    if map.capacity() <= map.len().max(min_retained_capacity).saturating_mul(4) {
        return;
    }

    let retained = map.len().max(min_retained_capacity);
    let mut rebuilt = HashMap::default();
    rebuilt.reserve(retained);
    rebuilt.extend(map.drain());
    *map = rebuilt;
}

struct ScopeEntry {
    id: usize,
    scope: Box<dyn Any>,
    on_changed: Rc<dyn ScopeChangedCallback>,
    observed: ObservedIds,
}

impl ScopeEntry {
    fn with_observed(
        id: usize,
        scope: Box<dyn Any>,
        on_changed: Rc<dyn ScopeChangedCallback>,
        observed: ObservedIds,
    ) -> Self {
        Self {
            id,
            scope,
            on_changed,
            observed,
        }
    }

    #[cfg(test)]
    fn new<T>(id: usize, scope: T, on_changed: Rc<dyn ScopeChangedCallback>) -> Self
    where
        T: Any + 'static,
    {
        Self::with_observed(id, Box::new(scope), on_changed, ObservedIds::new())
    }

    fn update_scope_if_same_callback<T, F>(&mut self, new_scope: &T) -> bool
    where
        T: Any + Clone + 'static,
        F: Fn(&dyn Any) + 'static,
    {
        self.update_scope(new_scope);
        (&*self.on_changed as &dyn Any).is::<F>()
    }

    fn update_scope_reusing_callback<T, F>(&mut self, new_scope: &T, callback: F) -> Result<F, F>
    where
        T: Any + Clone + 'static,
        F: Fn(&dyn Any) + 'static,
    {
        self.update_scope(new_scope);
        if let Some(stored) = Rc::get_mut(&mut self.on_changed)
            .and_then(|stored| (stored as &mut dyn Any).downcast_mut::<F>())
        {
            Ok(std::mem::replace(stored, callback))
        } else {
            Err(callback)
        }
    }

    #[cfg(test)]
    fn update<T>(&mut self, new_scope: &T, on_changed: Rc<dyn ScopeChangedCallback>)
    where
        T: Any + Clone + 'static,
    {
        self.update_scope(new_scope);
        self.on_changed = on_changed;
    }

    fn update_scope<T>(&mut self, new_scope: &T)
    where
        T: Any + Clone + 'static,
    {
        match self.scope.downcast_mut::<T>() {
            Some(stored) => stored.clone_from(new_scope),
            None => self.scope = Box::new(new_scope.clone()),
        }
    }

    fn matches_scope<T>(&self, scope: &T) -> bool
    where
        T: Any + Eq + 'static,
    {
        self.scope
            .downcast_ref::<T>()
            .is_some_and(|stored| stored == scope)
    }

    fn notify(&self) {
        (self.on_changed)(self.scope.as_ref());
    }
}

#[cfg(test)]
#[path = "tests/snapshot_state_observer_tests.rs"]
mod tests;
