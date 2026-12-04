use std::collections::VecDeque;
#[cfg(any(feature = "internal", test))]
use std::task::Waker;

use super::{FrameCallbackKind, RuntimeHandle, RuntimeInner};
use crate::FrameCallbackId;

struct FrameCallbackEntry {
    id: FrameCallbackId,
    kind: FrameCallbackKind,
    callback: FrameCallback,
}

struct DeadlineFrameCallbackEntry {
    due_nanos: u64,
    entry: FrameCallbackEntry,
}

pub(super) enum FrameCallback {
    Run(Box<dyn FnOnce(u64) + 'static>),
    #[cfg(any(feature = "internal", test))]
    Wake(Waker),
}

// Holds next-frame callbacks and future-deadline callbacks in strict
// registration-id order. Reusable buffers are reserved at registration so
// promoting due deadlines and draining a frame perform zero heap allocations.
#[derive(Default)]
pub(crate) struct FrameCallbackQueues {
    ready: VecDeque<FrameCallbackEntry>,
    deadlines: Vec<DeadlineFrameCallbackEntry>,
    deadlines_scratch: Vec<DeadlineFrameCallbackEntry>,
    due_deadlines: VecDeque<FrameCallbackEntry>,
}

impl FrameCallbackQueues {
    pub(super) fn len(&self) -> usize {
        self.ready.len() + self.due_deadlines.len() + self.deadlines.len()
    }

    pub(super) fn capacity(&self) -> usize {
        self.ready.capacity() + self.due_deadlines.capacity() + self.deadlines.capacity()
    }

    fn is_empty(&self) -> bool {
        self.ready.is_empty() && self.due_deadlines.is_empty() && self.deadlines.is_empty()
    }

    fn has_transient(&self) -> bool {
        let is_transient = |entry: &FrameCallbackEntry| entry.kind == FrameCallbackKind::Transient;
        self.ready.iter().any(is_transient)
            || self.due_deadlines.iter().any(is_transient)
            || self.deadlines.iter().any(|item| is_transient(&item.entry))
    }

    fn push(&mut self, due_nanos: u64, entry: FrameCallbackEntry) {
        if due_nanos == 0 {
            self.ready.push_back(entry);
            return;
        }
        self.deadlines
            .push(DeadlineFrameCallbackEntry { due_nanos, entry });
        let count = self.deadlines.len();
        if self.deadlines_scratch.capacity() < count {
            self.deadlines_scratch
                .reserve(count - self.deadlines_scratch.len());
        }
        if self.due_deadlines.capacity() < count {
            self.due_deadlines
                .reserve(count.saturating_sub(self.due_deadlines.len()));
        }
    }

    fn cancel(&mut self, id: FrameCallbackId) -> Option<FrameCallbackEntry> {
        if let Some(index) = self.ready.iter().position(|entry| entry.id == id) {
            return self.ready.remove(index);
        }
        if let Some(index) = self.due_deadlines.iter().position(|entry| entry.id == id) {
            return self.due_deadlines.remove(index);
        }
        self.deadlines
            .iter()
            .position(|item| item.entry.id == id)
            .map(|index| self.deadlines.remove(index).entry)
    }

    // Scans waiting deadlines once and partitions due entries into
    // `due_deadlines` in a single stable linear pass with zero shifts and
    // zero heap allocations.
    fn promote_due_deadlines(&mut self, next_frame_id: FrameCallbackId, frame_time_nanos: u64) {
        let any_due = self
            .deadlines
            .iter()
            .any(|item| item.entry.id < next_frame_id && item.due_nanos <= frame_time_nanos);
        if !any_due {
            return;
        }
        self.deadlines_scratch.clear();
        for item in self.deadlines.drain(..) {
            if item.entry.id < next_frame_id && item.due_nanos <= frame_time_nanos {
                self.due_deadlines.push_back(item.entry);
            } else {
                self.deadlines_scratch.push(item);
            }
        }
        std::mem::swap(&mut self.deadlines, &mut self.deadlines_scratch);
    }

    fn has_run_callbacks(&self, next_frame_id: FrameCallbackId) -> bool {
        let is_run = |entry: &FrameCallbackEntry| matches!(entry.callback, FrameCallback::Run(_));
        self.ready
            .iter()
            .take_while(|entry| entry.id < next_frame_id)
            .any(is_run)
            || self
                .due_deadlines
                .iter()
                .take_while(|entry| entry.id < next_frame_id)
                .any(is_run)
    }

    // Pops the earliest-registered due entry across `ready` and
    // `due_deadlines` in O(1), keeping strict registration order.
    fn pop_next_ready(&mut self, next_frame_id: FrameCallbackId) -> Option<FrameCallbackEntry> {
        let ready_id = self
            .ready
            .front()
            .filter(|entry| entry.id < next_frame_id)
            .map(|entry| entry.id);
        let due_id = self
            .due_deadlines
            .front()
            .filter(|entry| entry.id < next_frame_id)
            .map(|entry| entry.id);
        match (ready_id, due_id) {
            (Some(ready), Some(due)) if due < ready => self.due_deadlines.pop_front(),
            (Some(_), _) => self.ready.pop_front(),
            (None, Some(_)) => self.due_deadlines.pop_front(),
            (None, None) => None,
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "one file per runtime concern"
)]
impl RuntimeInner {
    pub(super) fn has_frame_callbacks(&self) -> bool {
        !self.frame_callbacks.borrow().is_empty()
    }

    pub(super) fn has_transient_frame_callbacks(&self) -> bool {
        self.frame_callbacks.borrow().has_transient()
    }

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
            .push(due_nanos, FrameCallbackEntry { id, kind, callback });
        self.schedule();
        id
    }

    // The frame time once the frame callback `id` has run. A waiting task's
    // entry takes `waker` when the one it holds would wake another task.
    #[cfg(any(feature = "internal", test))]
    pub(super) fn frame_waker_time(&self, id: FrameCallbackId, waker: &Waker) -> Option<u64> {
        let mut queues = self.frame_callbacks.borrow_mut();
        let Some(entry) = queues.ready.iter_mut().find(|entry| entry.id == id) else {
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
        let removed = self.frame_callbacks.borrow_mut().cancel(id);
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
        let runs_callbacks = {
            let mut queues = self.frame_callbacks.borrow_mut();
            queues.promote_due_deadlines(next_frame_id, frame_time_nanos);
            queues.has_run_callbacks(next_frame_id)
        };
        let drain = || {
            loop {
                let entry = self
                    .frame_callbacks
                    .borrow_mut()
                    .pop_next_ready(next_frame_id);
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
    /// [`crate::Runtime::last_frame_time_nanos`]).
    pub fn last_frame_time_nanos(&self) -> Option<u64> {
        self.inner
            .upgrade()
            .and_then(|inner| inner.last_frame_time_nanos.get())
    }
}
