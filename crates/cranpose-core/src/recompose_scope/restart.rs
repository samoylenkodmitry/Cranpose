use smallvec::SmallVec;

use super::{BodyRun, RecomposeScope, RecomposeScopeInner, ScopeFlag};
#[cfg(feature = "inspection")]
use crate::source_trace;
use crate::{Composer, StateId, collections::map::HashSet};

pub(super) type RecomposeClosure = Box<dyn FnMut(&Composer)>;
pub(super) type StateIds = SmallVec<[StateId; 2]>;

// A scope's `read_cursor` while no body of it runs.
pub(super) const NOT_READING: u32 = u32::MAX;
// A scope's `read_cursor` once the running body left the order of the reads
// before it.
pub(super) const DIVERGED: u32 = u32::MAX - 1;

// What a scope keeps of the states its bodies read, and the hand-written
// body that recomposes it.
#[derive(Default)]
pub(super) struct RestartPart {
    // The states the scope is subscribed to: what its last body read, in
    // read order.
    pub(super) subscriptions: StateIds,
    // What the body running now read so far, once it left the order of
    // `subscriptions`: `None` while it reads in order.
    pub(super) run: Option<StateIds>,
    // The states whose changes invalidated the scope since it last
    // recomposed.
    pub(super) invalidation_sources: StateIds,
    // A hand-written closure that recomposes the scope, where no
    // `#[composable]` function does.
    pub(super) closure: Option<RecomposeClosure>,
}

// What `RecomposeScope::note_read` made of a read.
pub(crate) enum ScopeRead {
    // The read repeats the last body's, so the state watches the scope.
    Watched,
    // The read went into the running body's reads; the state may not watch
    // the scope yet.
    Collected,
    // No body of the scope is running.
    NotReading,
}

pub(super) fn push_unique_state_id(ids: &mut StateIds, state_id: StateId) {
    if !ids.contains(&state_id) {
        ids.push(state_id);
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl RecomposeScopeInner {
    // Lends the scope's restart part, `None` while it has none, to `lend`
    // and puts it back. Nothing the part is lent to reaches the cell, which
    // stays empty meanwhile: putting the part back drops nothing, and a
    // scope without one runs no drop code.
    pub(super) fn with_restart<R>(
        &self,
        lend: impl FnOnce(&mut Option<Box<RestartPart>>) -> R,
    ) -> R {
        let mut part = self.restart.take();
        let result = lend(&mut part);
        if let Some(stale) = self.restart.replace(part) {
            drop(stale);
        }
        result
    }

    // Runs `read` on the scope's restart part, `None` while it has none.
    pub(super) fn read_restart<R>(&self, read: impl FnOnce(Option<&RestartPart>) -> R) -> R {
        self.with_restart(|part| read(part.as_deref()))
    }

    // Runs `update` on the scope's restart part, made first if it has none.
    pub(super) fn update_restart<R>(&self, update: impl FnOnce(&mut RestartPart) -> R) -> R {
        self.with_restart(|part| update(part.get_or_insert_default()))
    }

    pub(super) fn sync_subscription_state(&self, subscriptions: &[StateId]) {
        self.flags
            .set(ScopeFlag::HasSubscriptions, !subscriptions.is_empty());
        self.fast_state
            .set((subscriptions.len() == 1).then(|| subscriptions[0]));
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl RecomposeScope {
    pub(crate) fn record_state_subscription(&self, state_id: StateId) {
        self.inner.update_restart(|reads| {
            push_unique_state_id(&mut reads.subscriptions, state_id);
            if reads.run.is_none() {
                self.inner.sync_subscription_state(&reads.subscriptions);
            } else {
                self.inner.flags.set(ScopeFlag::HasSubscriptions, true);
            }
        });
    }

    // Starts collecting the states a body of the scope reads.
    pub(crate) fn begin_reads(&self) {
        self.inner.read_cursor.set(0);
    }

    // Fast path for a scope subscribed to a single state whose body keeps
    // reading only that state: checks `fast_state` and updates `read_cursor`
    // without cloning `RecomposeScope` or unboxing `RestartPart`.
    #[inline]
    pub(crate) fn try_fast_note_read(&self, state_id: StateId) -> bool {
        if self.inner.fast_state.get() != Some(state_id) {
            return false;
        }
        let cursor = self.inner.read_cursor.get();
        if cursor <= 1 {
            self.inner.read_cursor.set(1);
            return true;
        }
        false
    }

    // Notes that the body running now read `state_id`. While the body reads
    // what the last one read, in the same order, a read only moves the
    // cursor along the subscriptions, and the state is known to watch the
    // scope already; the first read off that order copies the reads so far
    // into the run's reads.
    #[inline]
    pub(crate) fn note_read(&self, state_id: StateId) -> ScopeRead {
        let cursor = self.inner.read_cursor.get();
        if cursor == NOT_READING {
            return ScopeRead::NotReading;
        }
        self.inner.update_restart(|reads| {
            if cursor == DIVERGED {
                if let Some(run) = &mut reads.run
                    && run.last() != Some(&state_id)
                {
                    run.push(state_id);
                }
                return ScopeRead::Collected;
            }
            let at = cursor as usize;
            let subscribed = &reads.subscriptions;
            if subscribed.get(at) == Some(&state_id) {
                self.inner.read_cursor.set(cursor + 1);
                return ScopeRead::Watched;
            }
            if at > 0 && subscribed[at - 1] == state_id {
                return ScopeRead::Watched;
            }
            let mut run = StateIds::from_slice(&subscribed[..at]);
            run.push(state_id);
            reads.run = Some(run);
            self.inner.read_cursor.set(DIVERGED);
            self.inner.fast_state.set(None);
            ScopeRead::Collected
        })
    }

    // Keeps the subscriptions the scope has: its body runs this pass without
    // the reads that made them, as a skipped body does.
    pub(crate) fn keep_reads(&self) {
        self.inner.read_cursor.set(NOT_READING);
    }

    // Ends collecting reads. A body that ran makes its reads the scope's
    // subscriptions and drops the states it did not read again, as Compose
    // does; a skipped or unfinished one keeps the subscriptions it had.
    #[inline]
    pub(crate) fn end_reads(&self, run: BodyRun) {
        let ran = run == BodyRun::Ran;
        let cursor = self.inner.read_cursor.replace(NOT_READING);
        // A skipped body that read in order keeps the subscriptions as they
        // are, as do a stateless body without subscriptions and a 1-state body
        // that read its single fast-slot state.
        if cursor == NOT_READING
            || (!ran && cursor != DIVERGED)
            || (cursor == 0 && !self.inner.flags.get(ScopeFlag::HasSubscriptions))
            || (cursor == 1 && self.inner.fast_state.get().is_some())
        {
            return;
        }
        self.settle_reads(cursor, ran);
    }

    // The part of `Self::end_reads` for a body that ran or left the
    // order of its reads: `cursor` is where the read cursor stood.
    #[inline(never)]
    fn settle_reads(&self, cursor: u32, ran: bool) {
        let id = self.id();
        let runtime = &self.inner.runtime;
        self.inner.with_restart(|reads| {
            let Some(reads) = reads.as_deref_mut() else {
                return;
            };
            let subscribed = &mut reads.subscriptions;
            if cursor != DIVERGED {
                // The body read a prefix of the subscriptions, in order.
                let read = cursor as usize;
                if ran && read < subscribed.len() {
                    for &state_id in &subscribed[read..] {
                        if !subscribed[..read].contains(&state_id) {
                            runtime.forget_state_scope(state_id, id);
                        }
                    }
                    subscribed.truncate(read);
                    self.inner.sync_subscription_state(subscribed);
                }
                return;
            }
            let Some(run) = reads.run.take() else {
                return;
            };
            if ran {
                for &state_id in subscribed.iter() {
                    if !run.contains(&state_id) {
                        runtime.forget_state_scope(state_id, id);
                    }
                }
                *subscribed = run;
            } else {
                for state_id in run {
                    push_unique_state_id(subscribed, state_id);
                }
            }
            self.inner.sync_subscription_state(subscribed);
        });
    }

    pub(super) fn record_unknown_invalidation_source(&self) {
        self.inner
            .flags
            .set(ScopeFlag::UnknownInvalidationSource, true);
        self.clear_invalidation_sources();
    }

    pub(super) fn clear_invalidation_sources(&self) {
        self.inner.with_restart(|reads| {
            if let Some(reads) = reads.as_deref_mut() {
                reads.invalidation_sources.clear();
            }
        });
    }

    pub(super) fn record_state_invalidation_source(&self, state_id: StateId) {
        if !self.inner.flags.get(ScopeFlag::UnknownInvalidationSource) {
            self.inner.update_restart(|reads| {
                push_unique_state_id(&mut reads.invalidation_sources, state_id);
            });
        }
    }

    // A write to `state_id` while the scope's body runs. After a read of it
    // in this run, the body composed from the value the write replaced: it
    // composes again once it closes, as Compose's does after a backward
    // write. A write before any read, as a provider's, needs no second run.
    #[inline(never)]
    pub(super) fn note_running_write(&self, state_id: StateId) {
        let cursor = self.inner.read_cursor.get();
        if cursor == NOT_READING || cursor == 0 {
            return;
        }
        if cursor == 1 && self.inner.fast_state.get() == Some(state_id) {
            self.request_pending_recompose();
            return;
        }
        let read = self.inner.read_restart(|reads| {
            reads.is_some_and(|reads| {
                if cursor == DIVERGED {
                    reads
                        .run
                        .as_ref()
                        .is_some_and(|run| run.contains(&state_id))
                } else {
                    reads.subscriptions[..cursor as usize].contains(&state_id)
                }
            })
        });
        if read {
            self.request_pending_recompose();
        }
    }

    // Registers `callback` as the code that recomposes the scope when state
    // its body read changes.
    pub(crate) fn set_recompose_callback<F>(&self, callback: F)
    where
        F: FnMut(&Composer) + 'static,
    {
        self.note_recompose_source();
        self.inner.recompose.set(None);
        self.inner
            .update_restart(|part| part.closure = Some(Box::new(callback)));
    }

    // Registers `body` as the function that recomposes the scope; the same
    // function stays as it is.
    #[inline]
    pub(crate) fn set_recompose_fn(&self, body: fn(&Composer)) {
        let same = self
            .inner
            .recompose
            .get()
            .is_some_and(|current| std::ptr::fn_addr_eq(current, body));
        if !same {
            self.set_recompose(body);
        }
    }

    #[inline(never)]
    fn set_recompose(&self, body: fn(&Composer)) {
        self.note_recompose_source();
        self.inner.recompose.set(Some(body));
        self.inner.with_restart(|part| {
            if let Some(part) = part.as_deref_mut() {
                part.closure = None;
            }
        });
    }

    // Kept out of line: the ESP32-S3 hot-code list places it in IRAM.
    #[inline(never)]
    pub(crate) fn run_recompose(&self, composer: &Composer) -> bool {
        #[cfg(feature = "inspection")]
        let _source_context = source_trace::restore_source_trace(&self.inner.source_trace.borrow());
        let Some(body) = self.inner.recompose.get() else {
            return self.run_recompose_closure(composer);
        };
        self.begin_reads();
        body(composer);
        self.end_reads(BodyRun::Ran);
        true
    }

    #[inline(never)]
    fn run_recompose_closure(&self, composer: &Composer) -> bool {
        let Some(mut closure) = self
            .inner
            .with_restart(|part| part.as_deref_mut().and_then(|part| part.closure.take()))
        else {
            return false;
        };
        self.begin_reads();
        self.inner.flags.set(ScopeFlag::Recomposing, true);
        closure(composer);
        self.inner.flags.set(ScopeFlag::Recomposing, false);
        self.end_reads(BodyRun::Ran);
        // The closure may have stored a new one for the scope while it ran.
        self.inner.update_restart(|part| {
            if part.closure.is_none() {
                part.closure = Some(closure);
            }
        });
        true
    }

    pub(crate) fn has_recompose_callback(&self) -> bool {
        self.inner.recompose.get().is_some()
            || self.inner.flags.get(ScopeFlag::Recomposing)
            || self
                .inner
                .read_restart(|part| part.is_some_and(|part| part.closure.is_some()))
    }

    // Whether a change of the state `state_id` alone invalidated the scope.
    pub(crate) fn invalidated_only_by_state(&self, state_id: StateId) -> bool {
        !self.inner.flags.get(ScopeFlag::UnknownInvalidationSource)
            && self.inner.read_restart(|reads| {
                reads.is_some_and(|reads| {
                    let sources = &reads.invalidation_sources;
                    !sources.is_empty() && sources.iter().all(|source| *source == state_id)
                })
            })
    }

    pub(crate) fn invalidated_only_by(&self, allowed_sources: &HashSet<StateId>) -> Option<bool> {
        if self.inner.flags.get(ScopeFlag::UnknownInvalidationSource) {
            return None;
        }
        self.inner.read_restart(|reads| {
            let sources = &reads?.invalidation_sources;
            (!sources.is_empty()).then(|| {
                sources
                    .iter()
                    .all(|source| allowed_sources.contains(source))
            })
        })
    }
}
