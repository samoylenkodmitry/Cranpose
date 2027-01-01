use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{
    DefaultScheduler, OwnedMutableState, Runtime, SnapshotStateObserver, scheduler_ref,
    snapshot_v2::take_transparent_observer_mutable_snapshot,
};

#[test]
fn a_read_observer_can_replace_itself_during_a_read() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let state = OwnedMutableState::with_runtime(0, runtime.handle());
    let snapshot = take_transparent_observer_mutable_snapshot(None, None);
    let reads = Rc::new(Cell::new(0));
    let seen = Rc::clone(&reads);
    let active = Rc::downgrade(&snapshot);
    snapshot.set_read_observer(Some(Rc::new(move |_| {
        seen.set(seen.get() + 1);
        active.upgrade().unwrap().set_read_observer(None);
    })));
    snapshot.enter(|| {
        state.get();
        state.get();
    });
    assert_eq!(reads.get(), 1, "the second read ran the removed observer");
}

#[test]
fn a_write_observer_can_replace_itself_and_write_another_state() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let first = OwnedMutableState::with_runtime(0, runtime.handle());
    let other = OwnedMutableState::with_runtime(0, runtime.handle());
    let snapshot = take_transparent_observer_mutable_snapshot(None, None);
    let writes = Rc::new(Cell::new(0));
    let seen = Rc::clone(&writes);
    let active = Rc::downgrade(&snapshot);
    let nested = other.handle();
    snapshot.set_write_observer(Some(Rc::new(move |_| {
        seen.set(seen.get() + 1);
        active.upgrade().unwrap().set_write_observer(None);
        nested.set(7);
    })));
    snapshot.enter(|| {
        first.set(1);
        assert_eq!(other.get(), 7, "the nested write was lost");
    });
    assert_eq!(writes.get(), 1, "the nested write ran the removed observer");
}

#[derive(Clone, PartialEq, Eq)]
struct Scope(usize);

impl Hash for Scope {
    fn hash<H: Hasher>(&self, state: &mut H) {
        0usize.hash(state);
    }
}

struct Released(Rc<Cell<usize>>);

impl Drop for Released {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

// A layout or a draw can write a state that another draw reads.
#[test]
fn a_write_inside_an_observed_pass_reaches_the_scopes_that_read_the_state() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let level = OwnedMutableState::with_runtime_structural_eq(0, runtime.handle());
    let other = OwnedMutableState::with_runtime(0, runtime.handle());
    let heard = Rc::new(RefCell::new(Vec::new()));
    let observer = SnapshotStateObserver::new(|callback| callback());
    observer.start();
    let sink = Rc::clone(&heard);
    let read = level.clone();
    observer.observe_reads(
        Scope(0),
        move |scope| sink.borrow_mut().push((scope.0, read.get_non_reactive())),
        || level.get(),
    );

    let layouts = SnapshotStateObserver::new(|callback| callback());
    for (pass, passes) in [&layouts, &layouts, &observer].into_iter().enumerate() {
        passes.observe_reads(
            Scope(1),
            |_| {},
            || {
                other.get();
                level.set(pass + 1);
                assert_eq!(heard.borrow().len(), pass, "the pass still runs");
            },
        );
    }
    assert_eq!(*heard.borrow(), [(0, 1), (0, 2), (0, 3)]);

    layouts.observe_reads(Scope(1), |_| {}, || level.set(3));
    assert_eq!(heard.borrow().len(), 3, "the pass wrote the same value");
}

#[test]
fn the_writes_of_a_pass_that_panics_are_told_together_with_the_next_pass() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let [first, second] =
        std::array::from_fn(|_| OwnedMutableState::with_runtime(0, runtime.handle()));
    let heard = Rc::new(RefCell::new(Vec::new()));
    let observer = SnapshotStateObserver::new(|callback| callback());
    observer.start();
    for (scope, state) in [&first, &second].into_iter().enumerate() {
        let sink = Rc::clone(&heard);
        let read = state.clone();
        observer.observe_reads(
            Scope(scope),
            move |scope| sink.borrow_mut().push((scope.0, read.get_non_reactive())),
            || state.get(),
        );
    }

    let layouts = SnapshotStateObserver::new(|callback| callback());
    let pass = || {
        layouts.observe_reads(
            Scope(2),
            |_| {},
            || {
                first.set(1);
                second.set(2);
                panic!("the pass stops here");
            },
        );
    };
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(pass));
    assert!(ended.is_err());
    assert_eq!(*heard.borrow(), [], "a panic runs no observer");

    layouts.observe_reads(Scope(2), |_| {}, || ());
    heard.borrow_mut().sort_unstable();
    assert_eq!(*heard.borrow(), [(0, 1), (1, 2)]);

    layouts.observe_reads(Scope(2), |_| {}, || ());
    assert_eq!(heard.borrow().len(), 2, "each write is told once");
}

#[test]
fn a_pass_that_panics_leaves_its_snapshot() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let level = OwnedMutableState::with_runtime(0, runtime.handle());
    let heard = Rc::new(Cell::new(0));
    let observer = SnapshotStateObserver::new(|callback| callback());
    observer.start();
    let read_level = || {
        let (sink, read) = (Rc::clone(&heard), level.clone());
        observer.observe_reads(
            Scope(0),
            move |_| sink.set(read.get_non_reactive()),
            || level.get(),
        )
    };
    assert_eq!(read_level(), 0);

    let pass = || observer.observe_reads(Scope(1), |_| {}, || panic!("the pass stops here"));
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(pass));
    assert!(ended.is_err());

    level.set(1);
    assert_eq!(heard.get(), 1, "the write left the pass that panicked");
    assert_eq!(read_level(), 1);
}

#[test]
fn selective_clear_preserves_colliding_scopes_and_releases_removed_callbacks() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let state = OwnedMutableState::with_runtime(0, runtime.handle());
    let observer = SnapshotStateObserver::new(|callback| callback());
    observer.start();
    let received = Rc::new(RefCell::new(Vec::new()));
    let released = Rc::new(Cell::new(0));
    for index in 0..8 {
        let received = Rc::clone(&received);
        let release = Released(Rc::clone(&released));
        observer.observe_reads(
            Scope(index),
            move |scope| {
                let _ = &release;
                received.borrow_mut().push(scope.0);
            },
            || state.get(),
        );
    }
    observer.clear_like(&Scope(9), |scope| scope.0 % 4 == 0);
    observer.clear_like(&0usize, |_| true);
    assert_eq!(released.get(), 2, "a scope of another type stays");
    observer.clear_if(|scope| scope.downcast_ref::<Scope>().is_some_and(|s| s.0 % 2 == 0));
    assert_eq!(released.get(), 4);
    observer.clear_if(<dyn std::any::Any>::is::<String>);
    state.set(1);
    assert_eq!(*received.borrow(), [1, 3, 5, 7]);

    received.borrow_mut().clear();
    let sink = Rc::clone(&received);
    observer.observe_reads(
        Scope(2),
        move |scope| sink.borrow_mut().push(scope.0),
        || state.get(),
    );
    observer.clear(&Scope(3));
    state.set(2);
    assert_eq!(*received.borrow(), [1, 5, 7, 2]);
    observer.clear_all();
    assert_eq!(released.get(), 8);
    received.borrow_mut().clear();
    state.set(3);
    assert!(received.borrow().is_empty());
}
