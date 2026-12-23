use std::sync::{Arc, Condvar, Mutex, PoisonError};

use web_time::Duration;

use super::CHANGES;

#[derive(Default)]
struct State {
    waiting: Option<(u64, Duration)>,
    checks: u64,
    expired_through: u64,
    persisted_through: u64,
    persisted_count: u64,
    refused_count: u64,
    released: bool,
}

pub(super) struct Inner {
    state: Mutex<State>,
    changed: Condvar,
}

static ACTIVE: Mutex<Option<Arc<Inner>>> = Mutex::new(None);

pub(super) fn active() -> Option<Arc<Inner>> {
    ACTIVE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(Arc::clone)
}

impl Inner {
    pub(super) fn begin_wait(&self, seen: u64, quiet: Duration) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.waiting = Some((seen, quiet));
        }
        self.changed.notify_all();
    }

    pub(super) fn end_wait(&self) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.waiting = None;
        }
        self.changed.notify_all();
    }

    pub(super) fn is_expired(&self, seen: u64) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .expired_through
            >= seen
    }

    pub(super) fn is_expired_or_released(&self, seen: u64) -> bool {
        let done = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.checks += 1;
            state.released || state.expired_through >= seen
        };
        self.changed.notify_all();
        done
    }

    pub(super) fn note_persisted(&self, revision: u64) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.persisted_through = state.persisted_through.max(revision);
            state.persisted_count += 1;
        }
        self.changed.notify_all();
    }

    // Asks for `revision`'s next try with a new expiry.
    pub(super) fn note_refused(&self, revision: u64) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.expired_through = revision.saturating_sub(1);
            state.refused_count += 1;
        }
        self.changed.notify_all();
    }
}

/// Drives the pipeline disk cache watcher's quiet-period deadlines
/// deterministically in integration tests.
pub struct QuietClock {
    inner: Arc<Inner>,
}

impl QuietClock {
    /// Installs a controlled quiet-period clock until dropped.
    pub fn install() -> Self {
        let inner = Arc::new(Inner {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
        });
        *ACTIVE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&inner));
        Self { inner }
    }

    /// Waits until the watcher is parked in a quiet wait covering every
    /// change already noted, returning `(revision, requested_quiet)`.
    pub fn wait_until_settled_quiet_wait(&self) -> (u64, Duration) {
        let target = CHANGES.revision();
        let waiting = self
            .inner
            .changed
            .wait_while(
                self.inner
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
                |state| !matches!(state.waiting, Some((rev, _)) if rev >= target),
            )
            .unwrap_or_else(PoisonError::into_inner)
            .waiting;
        waiting.expect("quiet wait revision")
    }

    /// Expires quiet deadlines up through `revision` and waits for the
    /// watcher to observe the notification.
    pub fn expire(&self, revision: u64) {
        let before_checks = {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.expired_through = state.expired_through.max(revision);
            state.checks
        };
        {
            let _held = CHANGES.lock();
            CHANGES.changed.notify_all();
        }
        let _state = self
            .inner
            .changed
            .wait_while(
                self.inner
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
                |state| state.checks == before_checks && state.persisted_through < revision,
            )
            .unwrap_or_else(PoisonError::into_inner);
    }

    /// Waits until the watcher finishes persisting at least `revision`.
    pub fn wait_until_persisted(&self, revision: u64) {
        let _state = self
            .inner
            .changed
            .wait_while(
                self.inner
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
                |state| state.persisted_through < revision,
            )
            .unwrap_or_else(PoisonError::into_inner);
    }

    /// Waits until a held folder refused `count` writes since this clock was
    /// installed.
    pub fn wait_until_refused(&self, count: u64) {
        let _state = self
            .inner
            .changed
            .wait_while(
                self.inner
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner),
                |state| state.refused_count < count,
            )
            .unwrap_or_else(PoisonError::into_inner);
    }

    /// How many quiet-period writes completed since this clock was installed.
    pub fn persisted_count(&self) -> u64 {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .persisted_count
    }
}

impl Drop for QuietClock {
    fn drop(&mut self) {
        {
            let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
            if active
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &self.inner))
            {
                *active = None;
            }
        }
        {
            let mut state = self
                .inner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.released = true;
        }
        self.inner.changed.notify_all();
        let _held = CHANGES.lock();
        CHANGES.changed.notify_all();
    }
}
