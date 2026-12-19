//! A value the platform's threads fill for the frame loop, with a flag that
//! says whether they changed it since the loop last took it: a frame with
//! nothing waiting takes no lock.

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

pub(crate) struct Pending<T> {
    waiting: AtomicBool,
    value: Mutex<T>,
}

impl<T> Pending<T> {
    pub(crate) const fn new(value: T) -> Self {
        Self {
            waiting: AtomicBool::new(false),
            value: Mutex::new(value),
        }
    }

    // Changes the value under its lock and marks it waiting for the loop.
    pub(crate) fn update<R>(&self, change: impl FnOnce(&mut T) -> R) -> R {
        let mut value = self.value.lock().unwrap_or_else(PoisonError::into_inner);
        let result = change(&mut value);
        // The flag goes up under the lock: a loop that took the change in
        // between would otherwise find the flag up again and lock for nothing.
        self.waiting.store(true, Ordering::Release);
        drop(value);
        result
    }

    // Swaps the value with `taken` when it waits, and says whether it did.
    // A change that lands while the flag is read is taken on the next call.
    pub(crate) fn take_into(&self, taken: &mut T) -> bool {
        if !self.waiting.load(Ordering::Acquire) {
            return false;
        }
        let mut value = self.value.lock().unwrap_or_else(PoisonError::into_inner);
        self.waiting.store(false, Ordering::Relaxed);
        std::mem::swap(&mut *value, taken);
        true
    }
}

impl<T: Default> Default for Pending<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

#[cfg(test)]
#[path = "tests/pending_tests.rs"]
mod tests;
