// Public verification that invalidating many scopes from one state write calls
// the scheduler once per write while preserving event-loop wakes across writes
// and from other threads.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use cranpose_core::{
    Composition, MemoryApplier, MutableState, Runtime, RuntimeScheduler, location_key,
    rememberMutableStateOf, scheduler_ref,
};

const WATCHERS: usize = 16;

type SeenLog = Rc<RefCell<Vec<(usize, u32)>>>;

struct MountedWatchers {
    composition: Composition<MemoryApplier>,
    state: MutableState<u32>,
    seen: SeenLog,
}

struct SchedulerState {
    calls: AtomicUsize,
    woken: Mutex<usize>,
    wake_cv: Condvar,
}

impl SchedulerState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            woken: Mutex::new(0),
            wake_cv: Condvar::new(),
        })
    }

    fn take_calls(&self) -> usize {
        self.calls.swap(0, Ordering::SeqCst)
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    fn wait_for_wake(&self, after: usize, timeout: std::time::Duration) -> Option<usize> {
        let (guard, result) = self
            .wake_cv
            .wait_timeout_while(
                self.woken
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                timeout,
                |count| *count <= after,
            )
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = *guard;
        drop(guard);
        (!result.timed_out()).then_some(count)
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
    fn wake_count(&self) -> usize {
        *self
            .woken
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

struct CountingScheduler(Arc<SchedulerState>);

impl RuntimeScheduler for CountingScheduler {
    fn schedule_frame(&self) {
        self.0.calls.fetch_add(1, Ordering::SeqCst);
        {
            let mut count = self
                .0
                .woken
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *count += 1;
        }
        self.0.wake_cv.notify_all();
    }
}

#[cranpose_macros::composable]
fn WatcherChild(index: usize, state: MutableState<u32>, seen: SeenLog) {
    let value = state.value();
    seen.borrow_mut().push((index, value));
}

fn mount_watchers(scheduler: &Arc<SchedulerState>) -> MountedWatchers {
    let runtime = Runtime::new(scheduler_ref(CountingScheduler(Arc::clone(scheduler))));
    let mut composition = Composition::with_runtime(MemoryApplier::new(), runtime);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let state_slot = Rc::new(RefCell::new(None::<MutableState<u32>>));
    let key = location_key(file!(), line!(), column!());
    let mut content = {
        let (seen, state_slot) = (Rc::clone(&seen), Rc::clone(&state_slot));
        move || {
            let state = rememberMutableStateOf(|| 0u32);
            *state_slot.borrow_mut() = Some(state);
            for index in 0..WATCHERS {
                cranpose_core::with_key(&index, || {
                    WatcherChild(index, state, Rc::clone(&seen));
                });
            }
        }
    };
    composition
        .render(key, &mut content)
        .expect("initial composition renders");
    let state = state_slot
        .borrow()
        .expect("state captured during initial composition");
    MountedWatchers {
        composition,
        state,
        seen,
    }
}

#[test]
fn state_invalidation_schedules_once_for_many_watchers() {
    let scheduler = SchedulerState::new();
    let MountedWatchers {
        mut composition,
        state,
        seen,
    } = mount_watchers(&scheduler);

    scheduler.take_calls();
    seen.borrow_mut().clear();

    // One write invalidating 16 watchers schedules the runtime once.
    state.set(1);
    assert_eq!(
        scheduler.take_calls(),
        1,
        "one state write across {WATCHERS} watchers must schedule once"
    );

    // Every watcher still recomposes on the next pass.
    composition
        .process_invalid_scopes()
        .expect("invalidated watchers recompose");
    assert_eq!(
        seen.borrow().len(),
        WATCHERS,
        "all {WATCHERS} watchers must recompose after batched invalidation"
    );
    assert!(
        seen.borrow().iter().all(|(_, value)| *value == 1),
        "every watcher must observe the updated value 1"
    );
}

#[test]
fn subsequent_state_write_still_wakes_scheduler_while_frame_pending() {
    let scheduler = SchedulerState::new();
    let runtime = Runtime::new(scheduler_ref(CountingScheduler(Arc::clone(&scheduler))));
    let mut composition = Composition::with_runtime(MemoryApplier::new(), runtime);
    let state_a = Rc::new(RefCell::new(None::<MutableState<u32>>));
    let state_b = Rc::new(RefCell::new(None::<MutableState<u32>>));
    let seen = Rc::new(RefCell::new(Vec::new()));
    let key = location_key(file!(), line!(), column!());
    let mut content = {
        let (state_a, state_b, seen) = (Rc::clone(&state_a), Rc::clone(&state_b), Rc::clone(&seen));
        move || {
            let a = rememberMutableStateOf(|| 0u32);
            let b = rememberMutableStateOf(|| 0u32);
            *state_a.borrow_mut() = Some(a);
            *state_b.borrow_mut() = Some(b);
            cranpose_core::with_key(&0usize, || WatcherChild(0, a, Rc::clone(&seen)));
            cranpose_core::with_key(&1usize, || WatcherChild(1, b, Rc::clone(&seen)));
        }
    };
    composition
        .render(key, &mut content)
        .expect("initial composition renders");
    let a = state_a.borrow().expect("state A initialized");
    let b = state_b.borrow().expect("state B initialized");

    // Leave `needs_frame` set from writing A, consume the scheduler wake,
    // then write B: the scheduler must still wake.
    a.set(1);
    assert_eq!(
        scheduler.take_calls(),
        1,
        "first write must wake the scheduler"
    );
    b.set(1);
    assert_eq!(
        scheduler.take_calls(),
        1,
        "second write while frame is already pending must still wake the scheduler"
    );
}

#[cfg(not(any(target_arch = "wasm32", target_os = "zkvm")))]
#[test]
fn cross_thread_write_wakes_sleeping_event_loop() {
    let scheduler = SchedulerState::new();
    let MountedWatchers {
        mut composition,
        state,
        seen,
    } = mount_watchers(&scheduler);
    let handle = composition.runtime_handle();
    let dispatcher = handle.dispatcher();

    // Drain any initial work, then wait for a background thread to post a write.
    handle.drain_ui();
    let before_post = scheduler.wake_count();
    let (write_tx, write_rx) = std::sync::mpsc::channel::<u32>();
    let worker = std::thread::spawn(move || {
        dispatcher.post(move || {
            write_tx.send(42).expect("write channel stays open");
        });
    });

    let after_post = scheduler
        .wait_for_wake(before_post, std::time::Duration::from_secs(2))
        .expect("posting a write from another thread must wake the event loop");
    worker.join().expect("worker thread exits cleanly");

    // Draining the posted message applies the state write across all watchers
    // and schedules one frame for the resulting invalidation.
    seen.borrow_mut().clear();
    scheduler.take_calls();
    handle.drain_ui();
    let next_value = write_rx
        .try_recv()
        .expect("posted callback ran on UI thread drain");
    state.set(next_value);
    assert_eq!(
        scheduler.take_calls(),
        1,
        "applying the cross-thread write across {WATCHERS} watchers must schedule once"
    );
    assert!(
        scheduler.wake_count() > after_post,
        "applying the write must wake the scheduler again"
    );

    composition
        .process_invalid_scopes()
        .expect("watchers recompose after cross-thread write");
    assert_eq!(
        seen.borrow().len(),
        WATCHERS,
        "all {WATCHERS} watchers must recompose with the cross-thread value"
    );
    assert!(
        seen.borrow().iter().all(|(_, value)| *value == 42),
        "every watcher must observe 42"
    );
}
