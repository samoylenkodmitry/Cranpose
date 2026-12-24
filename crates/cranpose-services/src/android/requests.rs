// The requests that Java answers later, each by the token that Java gives back.

use std::sync::{
    Mutex, MutexGuard, PoisonError,
    atomic::{AtomicI64, Ordering},
};

static NEXT_TOKEN: AtomicI64 = AtomicI64::new(1);

// The open requests of one kind. A person opens one chooser at a time, so a
// list serves them.
pub(super) struct Requests<T>(Mutex<Vec<(i64, T)>>);

impl<T> Requests<T> {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    // Keeps `request` and names it with a token that no other request has.
    pub(super) fn insert(&self, request: T) -> i64 {
        let token = NEXT_TOKEN.fetch_add(1, Ordering::Relaxed);
        self.open().push((token, request));
        token
    }

    // The answer of `read` for the request at `token`, or none after its end.
    pub(super) fn with<R>(&self, token: i64, read: impl FnOnce(&mut T) -> R) -> Option<R> {
        self.open()
            .iter_mut()
            .find(|(kept, _)| *kept == token)
            .map(|(_, request)| read(request))
    }

    pub(super) fn remove(&self, token: i64) {
        self.open().retain(|(kept, _)| *kept != token);
    }

    fn open(&self) -> MutexGuard<'_, Vec<(i64, T)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
