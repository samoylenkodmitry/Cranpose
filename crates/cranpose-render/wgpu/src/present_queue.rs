// Lightweight single-producer single-consumer queues for the present thread.
// Replaces `std::sync::mpsc` on large frame-packet types so release builds do
// not monomorphize all three `std::sync::mpmc` channel flavors per payload.

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, PoisonError},
};

pub(crate) enum TryRecvError {
    Empty,
    Disconnected,
}

pub(crate) enum TrySendError<T> {
    Full(T),
    Disconnected(T),
}

struct QueueState<T> {
    items: VecDeque<T>,
    capacity: Option<usize>,
    sender_closed: bool,
    receiver_closed: bool,
}

struct Shared<T> {
    state: Mutex<QueueState<T>>,
    wake: Condvar,
}

pub(crate) struct PresentSender<T>(Arc<Shared<T>>);

pub(crate) struct PresentReceiver<T>(Arc<Shared<T>>);

pub(crate) fn unbounded<T>(initial_capacity: usize) -> (PresentSender<T>, PresentReceiver<T>) {
    make(initial_capacity, None)
}

pub(crate) fn bounded<T>(capacity: usize) -> (PresentSender<T>, PresentReceiver<T>) {
    make(capacity, Some(capacity))
}

fn make<T>(
    initial_capacity: usize,
    capacity: Option<usize>,
) -> (PresentSender<T>, PresentReceiver<T>) {
    let shared = Arc::new(Shared {
        state: Mutex::new(QueueState {
            items: VecDeque::with_capacity(initial_capacity),
            capacity,
            sender_closed: false,
            receiver_closed: false,
        }),
        wake: Condvar::new(),
    });
    (PresentSender(Arc::clone(&shared)), PresentReceiver(shared))
}

impl<T> PresentSender<T> {
    pub(crate) fn send(&self, item: T) -> Result<(), T> {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if state.receiver_closed {
                return Err(item);
            }
            if !state.capacity.is_some_and(|cap| state.items.len() >= cap) {
                state.items.push_back(item);
                drop(state);
                self.0.wake.notify_one();
                return Ok(());
            }
            state = self
                .0
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub(crate) fn try_send(&self, item: T) -> Result<(), TrySendError<T>> {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.receiver_closed {
            return Err(TrySendError::Disconnected(item));
        }
        if state.capacity.is_some_and(|cap| state.items.len() >= cap) {
            return Err(TrySendError::Full(item));
        }
        state.items.push_back(item);
        drop(state);
        self.0.wake.notify_one();
        Ok(())
    }
}

impl<T> Drop for PresentSender<T> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.sender_closed = true;
        drop(state);
        self.0.wake.notify_all();
    }
}

impl<T> PresentReceiver<T> {
    pub(crate) fn recv(&self) -> Option<T> {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let wake_sender = state.capacity.is_some_and(|cap| state.items.len() >= cap);
            if let Some(item) = state.items.pop_front() {
                drop(state);
                if wake_sender {
                    self.0.wake.notify_one();
                }
                return Some(item);
            }
            if state.sender_closed {
                return None;
            }
            state = self
                .0
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub(crate) fn try_recv(&self) -> Result<T, TryRecvError> {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        let wake_sender = state.capacity.is_some_and(|cap| state.items.len() >= cap);
        if let Some(item) = state.items.pop_front() {
            drop(state);
            if wake_sender {
                self.0.wake.notify_one();
            }
            Ok(item)
        } else if state.sender_closed {
            Err(TryRecvError::Disconnected)
        } else {
            Err(TryRecvError::Empty)
        }
    }
}

impl<T> Drop for PresentReceiver<T> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.receiver_closed = true;
        let drained: VecDeque<T> = std::mem::take(&mut state.items);
        drop(state);
        self.0.wake.notify_all();
        drop(drained);
    }
}
