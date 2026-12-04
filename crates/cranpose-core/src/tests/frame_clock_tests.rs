use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

use super::*;
use crate::{DefaultScheduler, Runtime};

thread_local! {
    static WAKE_CLOCK: std::cell::RefCell<Option<FrameClock>> = const { std::cell::RefCell::new(None) };
}

/// Registers a frame callback when woken, which borrows the runtime's frame
/// callbacks.
struct RegisterFrameCallbackOnWake;

impl Wake for RegisterFrameCallbackOnWake {
    fn wake(self: Arc<Self>) {
        WAKE_CLOCK.with(|clock| {
            if let Some(clock) = clock.borrow().as_ref() {
                drop(clock.with_frame_nanos(|_| {}));
            }
        });
    }
}

#[test]
fn next_frame_wakes_after_releasing_the_frame_callbacks() {
    let runtime = Runtime::new(Arc::new(DefaultScheduler));
    let handle = runtime.handle();
    let clock = runtime.frame_clock();
    let mut next_frame = Box::pin(clock.next_frame());

    WAKE_CLOCK.with(|slot| *slot.borrow_mut() = Some(clock.clone()));
    let waker = Waker::from(Arc::new(RegisterFrameCallbackOnWake));
    let mut context = Context::from_waker(&waker);
    assert_eq!(next_frame.as_mut().poll(&mut context), Poll::Pending);
    assert_eq!(next_frame.as_mut().poll(&mut context), Poll::Pending);

    let result = catch_unwind(AssertUnwindSafe(|| {
        handle.drain_frame_callbacks(123);
    }));
    WAKE_CLOCK.with(|slot| *slot.borrow_mut() = None);

    assert!(
        result.is_ok(),
        "the runtime must release its frame callbacks before waking a task"
    );
    assert_eq!(next_frame.as_mut().poll(&mut context), Poll::Ready(123));
}

#[test]
fn frame_callback_registration_tracks_transient_and_perpetual_work() {
    let runtime = Runtime::new(Arc::new(DefaultScheduler));
    let handle = runtime.handle();
    let clock = runtime.frame_clock();
    let transient = clock.with_frame_nanos(|_| {});
    let perpetual_handle = handle.clone();
    let perpetual = clock.with_perpetual_frame_nanos(move |_| {
        perpetual_handle.register_perpetual_frame_callback(|_| {});
    });

    assert!(handle.has_frame_callbacks());
    assert!(handle.has_transient_frame_callbacks());

    transient.cancel();
    assert!(handle.has_frame_callbacks());
    assert!(!handle.has_transient_frame_callbacks());

    handle.drain_frame_callbacks(123);
    assert!(handle.has_frame_callbacks());
    assert!(!handle.has_transient_frame_callbacks());
    drop(perpetual);
    handle.drain_frame_callbacks(456);
    assert!(!handle.has_frame_callbacks());
}

#[test]
fn deadline_frame_callback_waits_until_due_without_firing_early_and_fires_on_late_frame() {
    let runtime = Runtime::new(Arc::new(DefaultScheduler));
    let handle = runtime.handle();
    let clock = runtime.frame_clock();
    let fired = Arc::new(std::sync::atomic::AtomicU64::new(0));

    let fired_cb = Arc::clone(&fired);
    let _reg = clock.at_frame_nanos(200_000_000, move |nanos| {
        fired_cb.store(nanos, std::sync::atomic::Ordering::SeqCst);
    });
    assert!(handle.has_transient_frame_callbacks());

    // Intermediate frames before due_nanos leave the callback queued without running it.
    handle.drain_frame_callbacks(50_000_000);
    handle.drain_frame_callbacks(199_999_999);
    assert_eq!(fired.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(handle.has_transient_frame_callbacks());

    // First frame at or after due_nanos runs it once and clears transient work.
    handle.drain_frame_callbacks(250_000_000);
    assert_eq!(fired.load(std::sync::atomic::Ordering::SeqCst), 250_000_000);
    assert!(!handle.has_transient_frame_callbacks());

    // Cancelling before due_nanos removes the callback so it never runs.
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cancelled_cb = Arc::clone(&cancelled);
    let reg = clock.at_frame_nanos(400_000_000, move |_| {
        cancelled_cb.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    reg.cancel();
    assert!(!handle.has_transient_frame_callbacks());
    handle.drain_frame_callbacks(500_000_000);
    assert!(!cancelled.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn waiting_deadlines_leave_ordinary_callbacks_in_fifo_order_and_promote_once_due() {
    let runtime = Runtime::new(Arc::new(DefaultScheduler));
    let handle = runtime.handle();
    let clock = runtime.frame_clock();
    let order = Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));

    let push = |tag: &'static str| {
        let order = Arc::clone(&order);
        move |_: u64| order.lock().unwrap().push(tag)
    };

    let _far = clock.at_frame_nanos(500_000_000, push("far"));
    let _near = clock.at_frame_nanos(200_000_000, push("near"));
    let _first = clock.with_frame_nanos(push("first"));
    let _second = clock.with_frame_nanos(push("second"));

    handle.drain_frame_callbacks(100_000_000);
    assert_eq!(*order.lock().unwrap(), vec!["first", "second"]);
    assert!(handle.has_transient_frame_callbacks());

    let _third = clock.with_frame_nanos(push("third"));
    handle.drain_frame_callbacks(200_000_000);
    assert_eq!(
        *order.lock().unwrap(),
        vec!["first", "second", "third", "near"]
    );
    assert!(handle.has_transient_frame_callbacks());

    handle.drain_frame_callbacks(500_000_000);
    assert_eq!(
        *order.lock().unwrap(),
        vec!["first", "second", "third", "near", "far"]
    );
    assert!(!handle.has_transient_frame_callbacks());
}
