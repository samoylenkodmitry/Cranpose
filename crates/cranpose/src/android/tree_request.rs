//! A reader's wait for the app's tree. The host's UI thread answers a reader;
//! the app's thread owns the tree. The first read therefore waits until the
//! app has queued its tree for the host, within a bound.

use std::{
    sync::{
        Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    // Nobody, since the app last answered.
    Nobody,
    // A reader that waits.
    Waiting,
    // A reader that waited in vain. The next one does not wait before the
    // app has answered.
    InVain,
}

struct Request {
    asked: Asked,
    // Whether the app's loop can answer: it runs, and it does not itself
    // wait for the UI thread.
    answers: bool,
}

pub(crate) struct TreeRequest {
    request: Mutex<Request>,
    changed: Condvar,
    // Whether a reader asked since the last answer: a frame without one takes
    // no lock.
    pending: AtomicBool,
}

impl TreeRequest {
    pub(crate) const fn new() -> Self {
        Self {
            request: Mutex::new(Request {
                asked: Asked::Nobody,
                answers: false,
            }),
            changed: Condvar::new(),
            pending: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Request> {
        self.request.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Whether the app's loop runs, so that a reader may wait for it.
    pub(crate) fn set_answers(&self, answers: bool) {
        self.lock().answers = answers;
        self.changed.notify_all();
    }

    // Runs `call`, in which the app's thread waits for the UI thread: a
    // reader on that thread stops its wait, as each would wait for the other.
    pub(crate) fn while_app_waits<R>(&self, call: impl FnOnce() -> R) -> R {
        self.set_answers(false);
        let result = call();
        self.set_answers(true);
        result
    }

    // Waits until the app answers, for `bound` at most, after `wake` woke its
    // loop. Returns whether it answered.
    pub(crate) fn wait(&self, bound: Duration, wake: impl FnOnce()) -> bool {
        let mut request = self.lock();
        let waits = request.answers && request.asked != Asked::InVain;
        request.asked = if waits { Asked::Waiting } else { Asked::InVain };
        self.pending.store(true, Ordering::Release);
        drop(request);
        wake();
        if !waits {
            return false;
        }
        let (mut request, _) = self
            .changed
            .wait_timeout_while(self.lock(), bound, |request| {
                request.asked == Asked::Waiting && request.answers
            })
            .unwrap_or_else(PoisonError::into_inner);
        let answered = request.asked == Asked::Nobody;
        if !answered {
            request.asked = Asked::InVain;
        }
        answered
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }

    // The host has what the app can give it: readers read on.
    pub(crate) fn answer(&self) {
        let mut request = self.lock();
        request.asked = Asked::Nobody;
        // Under the lock: a reader that asks from here on is a new one.
        self.pending.store(false, Ordering::Relaxed);
        drop(request);
        self.changed.notify_all();
    }
}

#[cfg(test)]
#[path = "tests/tree_request_tests.rs"]
mod tests;
