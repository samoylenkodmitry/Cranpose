#[cfg(any(feature = "internal", test))]
use std::task::Waker;

use super::{FrameCallbackKind, RuntimeHandle, RuntimeInner};
use crate::FrameCallbackId;

pub(crate) struct FrameCallbackEntry {
    id: FrameCallbackId,
    pub(super) kind: FrameCallbackKind,
    due_nanos: u64,
    callback: FrameCallback,
}

pub(super) enum FrameCallback {
    Run(Box<dyn FnOnce(u64) + 'static>),
    #[cfg(any(feature = "internal", test))]
    Wake(Waker),
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "one file per runtime concern"
)]
impl RuntimeInner {
    pub(super) fn register_frame_callback(
        &self,
        kind: FrameCallbackKind,
        due_nanos: u64,
        callback: FrameCallback,
    ) -> FrameCallbackId {
        let id = self.next_frame_callback_id.get();
        self.next_frame_callback_id.set(id + 1);
        self.frame_callbacks
            .borrow_mut()
            .push_back(FrameCallbackEntry {
                id,
                kind,
                due_nanos,
                callback,
            });
        self.schedule();
        id
    }

    // The frame time once the frame callback `id` has run. A waiting task's
    // entry takes `waker` when the one it holds would wake another task.
    #[cfg(any(feature = "internal", test))]
    pub(super) fn frame_waker_time(&self, id: FrameCallbackId, waker: &Waker) -> Option<u64> {
        let mut callbacks = self.frame_callbacks.borrow_mut();
        let Some(entry) = callbacks.iter_mut().find(|entry| entry.id == id) else {
            return self.last_frame_time_nanos.get();
        };
        if let FrameCallback::Wake(held) = &mut entry.callback
            && !held.will_wake(waker)
        {
            held.clone_from(waker);
        }
        None
    }

    pub(super) fn cancel_frame_callback(&self, id: FrameCallbackId) {
        let removed = {
            let mut callbacks = self.frame_callbacks.borrow_mut();
            callbacks
                .iter()
                .position(|entry| entry.id == id)
                .and_then(|index| callbacks.remove(index))
        };
        drop(removed);
        self.clear_needs_frame_if_idle();
    }

    pub(super) fn drain_frame_callbacks(&self, frame_time_nanos: u64) {
        if self
            .last_frame_time_nanos
            .get()
            .is_some_and(|previous| frame_time_nanos <= previous)
        {
            return;
        }
        self.last_frame_time_nanos.set(Some(frame_time_nanos));
        let next_frame_id = self.next_frame_callback_id.get();
        let drain = || {
            loop {
                let entry = {
                    let mut callbacks = self.frame_callbacks.borrow_mut();
                    callbacks
                        .iter()
                        .position(|entry| {
                            entry.id < next_frame_id && entry.due_nanos <= frame_time_nanos
                        })
                        .and_then(|index| callbacks.remove(index))
                };
                let Some(entry) = entry else {
                    break;
                };
                match entry.callback {
                    FrameCallback::Run(callback) => callback(frame_time_nanos),
                    #[cfg(any(feature = "internal", test))]
                    FrameCallback::Wake(waker) => waker.wake(),
                }
            }
        };
        // Callbacks write state in one snapshot. Waking a task or waiting on a
        // future deadline writes none, so those frames open no snapshot.
        let runs_callbacks = self.frame_callbacks.borrow().iter().any(|entry| {
            entry.id < next_frame_id
                && entry.due_nanos <= frame_time_nanos
                && matches!(entry.callback, FrameCallback::Run(_))
        });
        if runs_callbacks {
            let _ = crate::run_in_mutable_snapshot(drain);
        } else {
            drain();
        }

        self.clear_needs_frame_if_idle();
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "one file per runtime concern"
)]
impl RuntimeHandle {
    /// Registers `callback` to run once on the next frame with the frame time in nanoseconds.
    /// Returns `None` if the runtime is gone.
    pub fn register_frame_callback(
        &self,
        callback: impl FnOnce(u64) + 'static,
    ) -> Option<FrameCallbackId> {
        self.register_frame_callback_at(0, callback)
    }

    /// Registers `callback` to run once on the first frame whose timestamp reaches
    /// `due_nanos`, keeping the entry queued without per-frame re-registration until due.
    /// Returns `None` if the runtime is gone.
    pub fn register_frame_callback_at(
        &self,
        due_nanos: u64,
        callback: impl FnOnce(u64) + 'static,
    ) -> Option<FrameCallbackId> {
        self.inner.upgrade().map(|inner| {
            inner.register_frame_callback(
                FrameCallbackKind::Transient,
                due_nanos,
                FrameCallback::Run(Box::new(callback)),
            )
        })
    }

    /// Registers `callback` to run once on the next frame, for a long-lived loop that registers
    /// again after every frame. It does not count in `has_transient_frame_callbacks`.
    pub fn register_perpetual_frame_callback(
        &self,
        callback: impl FnOnce(u64) + 'static,
    ) -> Option<FrameCallbackId> {
        self.inner.upgrade().map(|inner| {
            inner.register_frame_callback(
                FrameCallbackKind::Perpetual,
                0,
                FrameCallback::Run(Box::new(callback)),
            )
        })
    }

    // Wakes the task of `waker` at the next frame, whose time it then reads
    // with `frame_waker_time`.
    #[cfg(any(feature = "internal", test))]
    pub(crate) fn register_frame_waker(
        &self,
        kind: FrameCallbackKind,
        waker: Waker,
    ) -> Option<FrameCallbackId> {
        self.inner
            .upgrade()
            .map(|inner| inner.register_frame_callback(kind, 0, FrameCallback::Wake(waker)))
    }

    // The frame time once the frame waker `id` has run; until then its
    // entry wakes `waker`.
    #[cfg(any(feature = "internal", test))]
    pub(crate) fn frame_waker_time(&self, id: FrameCallbackId, waker: &Waker) -> Option<u64> {
        self.inner
            .upgrade()
            .and_then(|inner| inner.frame_waker_time(id, waker))
    }

    /// Cancels the frame callback `id` if it has not run.
    pub fn cancel_frame_callback(&self, id: FrameCallbackId) {
        if let Some(inner) = self.inner.upgrade() {
            inner.cancel_frame_callback(id);
        }
    }

    /// Delivers callbacks registered before this display frame. Timestamps use
    /// one monotonic nanosecond epoch; duplicate or older timestamps are ignored.
    /// A callback registered during delivery waits for a newer frame timestamp.
    pub fn drain_frame_callbacks(&self, frame_time_nanos: u64) {
        if let Some(inner) = self.inner.upgrade() {
            inner.drain_frame_callbacks(frame_time_nanos);
        }
    }

    /// Animation-clock time of the most recent frame-callback drain (see
    /// [`Runtime::last_frame_time_nanos`]).
    pub fn last_frame_time_nanos(&self) -> Option<u64> {
        self.inner
            .upgrade()
            .and_then(|inner| inner.last_frame_time_nanos.get())
    }
}
