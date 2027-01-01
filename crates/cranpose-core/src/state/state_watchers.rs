use std::{
    cell::{Cell, RefCell},
    hash::{BuildHasher, BuildHasherDefault},
    num::NonZeroU32,
    rc::Weak,
};

use smallvec::SmallVec;

use super::Subscribers;
use crate::{
    RecomposeScope, RecomposeScopeInner, RuntimeHandle, ScopeId, StateId,
    collections::WordHasher,
    debug_trace::debug_record_scope_invalidation,
    runtime::{InvalidationBatch, StateArena},
    with_current_composer_opt,
};

// How many readers a state invalidates from a list on the stack.
const INLINE_READERS: usize = 4;
// Below this reader count a linear scan beats allocating a slot index.
const INDEX_THRESHOLD: usize = 16;
// Drop an existing index only below half the threshold so flipping across the
// boundary does not reallocate.
const INDEX_DROP_THRESHOLD: usize = INDEX_THRESHOLD / 2;

type Watcher = (ScopeId, Weak<RecomposeScopeInner>);

#[derive(Clone, Copy)]
enum RemoveWhen {
    Always,
    IfDead,
}

impl RemoveWhen {
    fn matches(self, watcher: &Weak<RecomposeScopeInner>) -> bool {
        match self {
            Self::Always => true,
            Self::IfDead => watcher.strong_count() == 0,
        }
    }
}

#[derive(Clone, Copy)]
enum CompactMode {
    HolesOnly,
    LiveOnly,
}

fn encode_slot(slot: usize) -> NonZeroU32 {
    slot.checked_add(1)
        .and_then(|n| u32::try_from(n).ok())
        .and_then(NonZeroU32::new)
        .expect("watcher slot overflow")
}

fn decode_slot(token: NonZeroU32) -> usize {
    (token.get() - 1) as usize
}

// Open-addressed backward-shift index keyed by ScopeId; allocated only once a
// state exceeds `INDEX_THRESHOLD` live watchers.
struct SlotIndex {
    buckets: Vec<Option<NonZeroU32>>,
}

impl SlotIndex {
    fn rebuild(&mut self, entries: &[Option<Watcher>], cap: usize) {
        let current = self.buckets.len();
        if current >= cap && current <= cap.saturating_mul(2) {
            self.buckets.fill(None);
        } else {
            self.buckets = vec![None; cap];
        }
        for (slot, entry) in entries.iter().enumerate() {
            if let Some((id, _)) = entry {
                self.insert(entries, *id, slot);
            }
        }
    }

    fn bucket_of(&self, id: ScopeId) -> usize {
        let mask = (self.buckets.len() - 1) as u64;
        let hash = BuildHasherDefault::<WordHasher>::default().hash_one(id);
        usize::try_from(hash & mask).unwrap_or(0)
    }

    fn find_bucket(&self, entries: &[Option<Watcher>], id: ScopeId) -> (usize, Option<usize>) {
        let mask = self.buckets.len() - 1;
        let mut pos = self.bucket_of(id);
        loop {
            let Some(token) = self.buckets[pos] else {
                return (pos, None);
            };
            let slot = decode_slot(token);
            if entries[slot].as_ref().is_some_and(|(key, _)| *key == id) {
                return (pos, Some(slot));
            }
            pos = (pos + 1) & mask;
        }
    }

    fn insert(&mut self, entries: &[Option<Watcher>], id: ScopeId, slot: usize) {
        let (pos, _) = self.find_bucket(entries, id);
        self.buckets[pos] = Some(encode_slot(slot));
    }

    fn remove_bucket(&mut self, entries: &[Option<Watcher>], mut empty: usize) {
        let mask = self.buckets.len() - 1;
        let mut cur = (empty + 1) & mask;
        while let Some(token) = self.buckets[cur] {
            let Some((key, _)) = entries[decode_slot(token)].as_ref() else {
                break;
            };
            let home = self.bucket_of(*key);
            if (empty.wrapping_sub(home) & mask) < (cur.wrapping_sub(home) & mask) {
                self.buckets[empty] = Some(token);
                empty = cur;
            }
            cur = (cur + 1) & mask;
        }
        self.buckets[empty] = None;
    }
}

// Watchers stored in registration order so invalidation never depends on
// pointer-keyed hash bucket order while large fan-out states stay O(1).
#[derive(Default)]
pub(super) struct WatcherList {
    entries: Vec<Option<Watcher>>,
    live: usize,
    index: Option<Box<SlotIndex>>,
}

impl WatcherList {
    pub(super) fn len(&self) -> usize {
        self.live
    }

    fn is_sparse(&self) -> bool {
        self.entries.capacity() > self.live.saturating_mul(4).max(32)
    }

    fn find_slot(&self, id: ScopeId) -> Option<usize> {
        if let Some(index) = self.index.as_deref() {
            return index.find_bucket(&self.entries, id).1;
        }
        self.entries
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|(key, _)| *key == id))
    }

    fn clear_slot(&mut self, id: ScopeId, slot: usize) {
        if let Some(index) = self.index.as_deref_mut()
            && let (bucket, Some(_)) = index.find_bucket(&self.entries, id)
        {
            index.remove_bucket(&self.entries, bucket);
        }
        self.entries[slot] = None;
        self.live -= 1;
    }

    #[cold]
    #[inline(never)]
    fn sync_index(&mut self) {
        let min_live = if self.index.is_some() {
            INDEX_DROP_THRESHOLD
        } else {
            INDEX_THRESHOLD
        };
        if self.live <= min_live {
            self.index = None;
            return;
        }
        let cap = self.live.saturating_mul(2).next_power_of_two();
        let index = self.index.get_or_insert_with(|| {
            Box::new(SlotIndex {
                buckets: Vec::new(),
            })
        });
        index.rebuild(&self.entries, cap);
    }

    #[cold]
    #[inline(never)]
    fn compact(&mut self, mode: CompactMode) -> usize {
        let before = self.live;
        let shrink = self.is_sparse();
        self.entries.retain(|slot| match slot {
            None => false,
            Some((_, w)) => matches!(mode, CompactMode::HolesOnly) || w.strong_count() > 0,
        });
        self.live = self.entries.len();
        if self.live == 0 {
            self.entries = Vec::new();
            self.index = None;
            return before;
        }
        if shrink {
            let mut tight = Vec::with_capacity(self.live);
            tight.append(&mut self.entries);
            self.entries = tight;
        }
        self.sync_index();
        before - self.live
    }

    fn register(&mut self, id: ScopeId, weak: Weak<RecomposeScopeInner>) -> Option<usize> {
        let mut removed = 0;
        if let Some(slot) = self.find_slot(id) {
            if self.entries[slot]
                .as_ref()
                .is_some_and(|(_, w)| w.strong_count() > 0)
            {
                return None;
            }
            self.clear_slot(id, slot);
            removed += 1;
        }
        let any_live = self.live > 0
            && self
                .entries
                .iter()
                .any(|slot| slot.as_ref().is_some_and(|(_, w)| w.strong_count() > 0));
        let full = !self.entries.is_empty() && self.entries.len() >= self.entries.capacity();
        let holey = self.entries.len() > self.live.saturating_mul(2).max(INDEX_THRESHOLD);
        if (self.live > 0 && !any_live) || full || holey {
            removed += self.compact(CompactMode::LiveOnly);
        }
        let slot = self.entries.len();
        self.entries.push(Some((id, weak)));
        self.live += 1;
        if let Some(index) = self.index.as_deref_mut()
            && self.live.saturating_mul(2) <= index.buckets.len()
        {
            index.insert(&self.entries, id, slot);
        } else if self.index.is_some() || self.live > INDEX_THRESHOLD {
            self.sync_index();
        }
        Some(removed)
    }

    fn remove(&mut self, scope_id: ScopeId, when: RemoveWhen) -> bool {
        let Some(slot) = self.find_slot(scope_id) else {
            return false;
        };
        if !self.entries[slot]
            .as_ref()
            .is_some_and(|(_, w)| when.matches(w))
        {
            return false;
        }
        if self.index.is_none() {
            self.entries.remove(slot);
            self.live -= 1;
            return true;
        }
        self.clear_slot(scope_id, slot);
        if self.is_sparse() {
            let _: usize = self.compact(CompactMode::HolesOnly);
        }
        true
    }

    #[cold]
    #[inline(never)]
    fn finish_removed_live(&mut self, removed: usize) {
        self.live -= removed;
        let _: usize = self.compact(CompactMode::HolesOnly);
    }

    fn retain_live(&mut self, mut on_live: impl FnMut(RecomposeScope)) -> usize {
        let mut removed = 0;
        for entry in &mut self.entries {
            let Some((_, scope)) = entry.as_ref() else {
                continue;
            };
            if let Some(inner) = scope.upgrade() {
                on_live(RecomposeScope { inner });
            } else {
                *entry = None;
                removed += 1;
            }
        }
        if removed > 0 {
            self.finish_removed_live(removed);
        }
        removed
    }
}

// The scopes that read a state and the runtime they recompose in, whatever
// the state's value type, so that registering a reader and invalidating the
// readers are compiled once for every state type.
pub(super) struct StateWatchers {
    pub(super) scopes: RefCell<WatcherList>,
    pub(super) runtime: RuntimeHandle,
    pub(super) state_id: Cell<Option<StateId>>,
}

impl StateWatchers {
    /// Adds `scope` to the state's watchers, saying whether it was new and
    /// whether the state thereby gained its first subscriber.
    ///
    /// Dead watchers still count as subscribers until pruned. They are
    /// pruned whenever no live one is left, so a reader arriving after every
    /// earlier one died still makes the state newly subscribed, and
    /// otherwise only when the map is full, before the insert would grow
    /// it: a state read by thousands of scopes, such as the density, must
    /// not scan them all for every new reader.
    pub(super) fn register_scope(
        &self,
        subscribers: &Subscribers,
        scope: &RecomposeScope,
    ) -> (bool, bool) {
        let Some(removed) = self
            .scopes
            .borrow_mut()
            .register(scope.id(), scope.downgrade())
        else {
            return (false, false);
        };
        subscribers.remove_scope_observers(removed);
        (true, subscribers.add_scope_observer())
    }

    pub(super) fn has_subscribers(&self, subscribers: &Subscribers) -> bool {
        let removed = self.scopes.borrow_mut().retain_live(|_| {});
        subscribers.remove_scope_observers(removed);
        subscribers.has_subscribers()
    }

    pub(super) fn forget_scope(&self, subscribers: &Subscribers, scope_id: ScopeId) {
        let removed = self
            .scopes
            .borrow_mut()
            .remove(scope_id, RemoveWhen::Always);
        subscribers.remove_scope_observers(usize::from(removed));
    }

    pub(super) fn unregister_scope(&self, subscribers: &Subscribers, scope_id: ScopeId) {
        let removed = self
            .scopes
            .borrow_mut()
            .remove(scope_id, RemoveWhen::IfDead);
        subscribers.remove_scope_observers(usize::from(removed));
    }

    // Invalidates the live scopes that read the state, whose value type is
    // named `type_name`, and drops the dead ones. The live ones are copied
    // first: invalidating one may run any code. A few stay on the stack;
    // more go to the arena's spare list.
    pub(super) fn invalidate(&self, subscribers: &Subscribers, type_name: &'static str) {
        if self.scopes.borrow().len() <= INLINE_READERS {
            let mut live = SmallVec::<[RecomposeScope; INLINE_READERS]>::new();
            self.copy_live(subscribers, |scope| live.push(scope));
            self.invalidate_each(&live, type_name);
            return;
        }
        let mut live = self
            .runtime
            .try_with_state_arena(StateArena::take_reader_list)
            .unwrap_or_default();
        self.copy_live(subscribers, |scope| live.push(scope));
        self.invalidate_each(&live, type_name);
        self.runtime
            .try_with_state_arena(|arena| arena.recycle_reader_list(live));
    }

    // Copies the live watchers to `on_live` in registration order and drops the dead ones.
    fn copy_live(&self, subscribers: &Subscribers, on_live: impl FnMut(RecomposeScope)) {
        let removed = self.scopes.borrow_mut().retain_live(on_live);
        subscribers.remove_scope_observers(removed);
    }

    fn invalidate_each(&self, live: &[RecomposeScope], type_name: &'static str) {
        if live.is_empty() {
            return;
        }
        let mut batch = InvalidationBatch::new(&self.runtime);
        let state_id = self.state_id.get();
        for watcher in live {
            debug_record_scope_invalidation(watcher.id(), state_id, type_name);
            if let Some(state_id) = state_id {
                watcher.invalidate_from_state_with(state_id, batch.as_mut());
            } else {
                watcher.invalidate_with(batch.as_mut());
            }
        }
    }
}

// Out of line, one function for every state type: each read of a state
// registers its reader here.
#[inline(never)]
pub(super) fn register_current_state_scope(watchers: &StateWatchers, subscribers: &Subscribers) {
    let state_id = watchers.state_id.get();
    let Some(Some((scope, read))) =
        with_current_composer_opt(|composer| composer.note_state_read(state_id))
    else {
        return;
    };
    let (registered, became_subscribed) = watchers.register_scope(subscribers, &scope);
    if let (crate::ScopeRead::NotReading, true, Some(state_id)) = (read, registered, state_id) {
        scope.record_state_subscription(state_id);
    }
    if became_subscribed {
        subscribers.notify_subscribers();
    }
}
