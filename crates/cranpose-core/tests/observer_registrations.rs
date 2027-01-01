use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{
    DefaultScheduler, OwnedMutableState, Runtime, SnapshotStateObserver, scheduler_ref, snapshot_v2,
};

#[derive(Clone, PartialEq, Eq)]
struct OrderScope(usize);

impl Hash for OrderScope {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

#[derive(Clone)]
struct PayloadScope {
    key: usize,
    payload: Rc<String>,
}

impl PartialEq for PayloadScope {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for PayloadScope {}

impl Hash for PayloadScope {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

fn apply_write<T: Clone + 'static>(state: &OwnedMutableState<T>, value: T) {
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| state.set(value));
    snap.apply().check();
}

#[derive(Clone, Copy)]
enum PairRead {
    First,
    Second,
    Both,
}

fn observe_pair(
    observer: &SnapshotStateObserver,
    scope_id: usize,
    notified: &Rc<RefCell<Vec<usize>>>,
    first: &OwnedMutableState<i32>,
    second: &OwnedMutableState<i32>,
    read: PairRead,
) {
    let sink = Rc::clone(notified);
    let (first, second) = (first.clone(), second.clone());
    observer.observe_reads(
        OrderScope(scope_id),
        move |scope| sink.borrow_mut().push(scope.0),
        move || {
            if matches!(read, PairRead::First | PairRead::Both) {
                let _: i32 = first.get();
            }
            if matches!(read, PairRead::Second | PairRead::Both) {
                let _: i32 = second.get();
            }
        },
    );
}

#[test]
fn snapshot_observer_multi_state_notifies_in_state_order_and_deduplicates() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let s1 = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let s2 = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let s3 = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    let notified: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    observe_pair(&observer, 0, &notified, &s1, &s2, PairRead::First);
    observe_pair(&observer, 1, &notified, &s1, &s2, PairRead::Both);
    observe_pair(&observer, 2, &notified, &s1, &s2, PairRead::Second);
    observe_pair(&observer, 3, &notified, &s1, &s2, PairRead::Both);

    apply_write(&s1, 1);
    assert_eq!(
        *notified.borrow(),
        vec![0, 1, 3],
        "single-state apply notifies readers in ascending entry order",
    );

    notified.borrow_mut().clear();
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| {
        s1.set(2);
        s2.set(2);
        s3.set(2);
    });
    snap.apply().check();
    let batch = notified.borrow().clone();
    assert!(
        batch == vec![0, 1, 3, 2] || batch == vec![1, 2, 3, 0],
        "multi-state apply notifies states in apply order and each state's scopes by id, deduplicated; got {batch:?}",
    );

    observer.clear(&OrderScope(1));
    observe_pair(&observer, 1, &notified, &s1, &s2, PairRead::Both);
    notified.borrow_mut().clear();
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| {
        s1.set(3);
        s2.set(3);
    });
    snap.apply().check();
    let batch = notified.borrow().clone();
    assert!(
        batch == vec![0, 3, 1, 2] || batch == vec![2, 3, 1, 0],
        "re-registered scope moves after earlier registrations per state while staying deduplicated; got {batch:?}",
    );

    observer.clear_all();
    assert!(
        !s1.as_state().has_subscribers() && !s2.as_state().has_subscribers(),
        "clear_all drops every state observation lease",
    );
    observer.stop();
}

#[test]
fn snapshot_observer_reobservation_preserves_leases_across_order_and_threshold() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let states: Vec<_> = (0..10)
        .map(|i| OwnedMutableState::with_runtime(i, runtime.handle()))
        .collect();
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    let hits = Rc::new(Cell::new(0_usize));
    let observe_indices = |indices: &[usize]| {
        let hits = Rc::clone(&hits);
        observer.observe_reads(
            OrderScope(7),
            move |_| hits.set(hits.get() + 1),
            || {
                for &idx in indices {
                    let _: usize = states[idx].get();
                }
            },
        );
    };

    observe_indices(&[0, 1]);
    observe_indices(&[0, 1]);
    observe_indices(&[1, 0]);
    observe_indices(&[0]);
    assert!(
        states[0].as_state().has_subscribers(),
        "kept state retains an active observation lease after reordering",
    );
    assert!(
        !states[1].as_state().has_subscribers(),
        "dropped state releases its lease without dropping kept state's lease",
    );

    let all: Vec<usize> = (0..states.len()).collect();
    observe_indices(&all);
    for (idx, state) in states.iter().enumerate() {
        assert!(
            state.as_state().has_subscribers(),
            "large observation retains subscriber lease for state {idx}",
        );
    }

    observe_indices(&[0, 2]);
    for (idx, state) in states.iter().enumerate() {
        assert_eq!(
            state.as_state().has_subscribers(),
            idx == 0 || idx == 2,
            "shrinking from large back to small updates leases accurately for state {idx}",
        );
    }

    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| states[2].set(99));
    snap.apply().check();
    assert_eq!(
        hits.get(),
        1,
        "retained small observation notifies on subsequent write",
    );

    observe_indices(&[]);
    assert!(
        !states[0].as_state().has_subscribers() && !states[2].as_state().has_subscribers(),
        "empty re-observation releases every remaining lease",
    );
    observer.stop();
}

fn large_bucket_multi_state_orders() -> (Vec<usize>, Vec<usize>) {
    let large_first: Vec<usize> = (0..42).filter(|&id| id != 14).collect();
    let small_only: Vec<usize> = (0..=41)
        .filter(|&id| id == 41 || (id < 41 && id != 14 && id != 15 && id % 3 == 0))
        .collect();
    let small_first: Vec<usize> = small_only
        .iter()
        .copied()
        .chain((0..41).filter(|&id| id != 14 && !small_only.contains(&id)))
        .collect();
    (large_first, small_first)
}

#[test]
fn snapshot_observer_large_bucket_preserves_ascending_order_and_leases() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let shared_large = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let shared_small = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    let notified: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let bind =
        |id, read| observe_pair(&observer, id, &notified, &shared_large, &shared_small, read);
    for id in 0..42 {
        let read = match (id != 15 && id != 41, id == 15 || id == 41 || id % 3 == 0) {
            (true, true) => PairRead::Both,
            (true, false) => PairRead::First,
            _ => PairRead::Second,
        };
        bind(id, read);
    }

    apply_write(&shared_large, 1);
    assert_eq!(
        *notified.borrow(),
        (0..41).filter(|&id| id != 15).collect::<Vec<_>>(),
        "large bucket (>32 scopes) notifies single-state apply in registration order",
    );

    // Detach and reattach scope 10 to exercise tombstone reuse, then remove 14
    // and attach scope 15 (entry_id between 13 and 16) via neighbor tombstone.
    bind(10, PairRead::Second);
    notified.borrow_mut().clear();
    apply_write(&shared_large, 2);
    assert_eq!(
        *notified.borrow(),
        (0..41)
            .filter(|&id| id != 10 && id != 15)
            .collect::<Vec<_>>(),
        "detached scope disappears from large bucket immediately",
    );
    bind(10, PairRead::First);
    observer.clear(&OrderScope(14));
    bind(15, PairRead::First);

    notified.borrow_mut().clear();
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| {
        shared_small.set(1);
        shared_large.set(3);
    });
    snap.apply().check();
    let (large_first, small_first) = large_bucket_multi_state_orders();
    let got = notified.borrow().clone();
    assert!(
        got == large_first || got == small_first,
        "multi-state apply preserves per-state registration order across tombstones; got {got:?}",
    );

    for id in 4..36 {
        observer.clear(&OrderScope(id));
    }
    notified.borrow_mut().clear();
    apply_write(&shared_large, 4);
    assert_eq!(
        *notified.borrow(),
        vec![0, 1, 2, 3, 36, 37, 38, 39, 40],
        "shrinking below tombstone threshold retains exact sorted survivors",
    );

    for id in 4..36 {
        bind(id, PairRead::First);
    }
    notified.borrow_mut().clear();
    apply_write(&shared_large, 5);
    let expected_readded: Vec<usize> = [0, 1, 2, 3, 36, 37, 38, 39, 40]
        .into_iter()
        .chain(4..36)
        .collect();
    assert_eq!(
        *notified.borrow(),
        expected_readded,
        "regrowing past threshold keeps new registrations after earlier survivors",
    );

    observer.clear_all();
    assert!(
        !shared_large.as_state().has_subscribers() && !shared_small.as_state().has_subscribers(),
        "clear_all drops every observation lease across buckets",
    );
    observer.stop();
}

#[test]
fn snapshot_observer_clear_during_own_block_unregisters_and_frees_callback() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let state = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    let notified = Rc::new(Cell::new(0_usize));
    let observe = |clear_self: bool| {
        let sink = Rc::clone(&notified);
        observer.observe_reads(
            OrderScope(7),
            move |_| sink.set(sink.get() + 1),
            || {
                let _: i32 = state.get();
                if clear_self {
                    observer.clear(&OrderScope(7));
                }
            },
        );
    };

    observe(false);
    observe(true);

    let write = |value| {
        let snap = snapshot_v2::take_mutable_snapshot(None, None);
        snap.enter(|| state.set(value));
        snap.apply().check();
    };
    write(1);
    assert_eq!(
        notified.get(),
        0,
        "scope cleared during its own observe_reads block is not re-registered",
    );
    assert_eq!(
        Rc::strong_count(&notified),
        1,
        "callback capture is freed once a scope clears itself during observation",
    );
    assert!(
        !state.as_state().has_subscribers(),
        "state lease is dropped when scope clears itself during observation",
    );

    // Same invariant holds for clear_all called inside an existing observation.
    observe(false);
    let sink = Rc::clone(&notified);
    observer.observe_reads(
        OrderScope(7),
        move |_| sink.set(sink.get() + 1),
        || {
            let _: i32 = state.get();
            observer.clear_all();
        },
    );
    write(2);
    assert_eq!(
        notified.get(),
        0,
        "scope cleared by clear_all during its own block stays unregistered",
    );
    assert_eq!(
        Rc::strong_count(&notified),
        1,
        "callback capture is freed after clear_all during observation",
    );
    observer.stop();
}

#[test]
fn snapshot_observer_nested_empty_observation_of_same_scope_unregisters_and_frees_callback() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let s1 = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let s2 = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    let notified = Rc::new(Cell::new(0_usize));
    let sink_initial = Rc::clone(&notified);
    observer.observe_reads(
        OrderScope(7),
        move |_| sink_initial.set(sink_initial.get() + 1),
        || {
            let _: i32 = s1.get();
        },
    );

    let sink_outer = Rc::clone(&notified);
    observer.observe_reads(
        OrderScope(7),
        move |_| sink_outer.set(sink_outer.get() + 1),
        || {
            let _: i32 = s1.get();
            let sink_inner = Rc::clone(&notified);
            observer.observe_reads(
                OrderScope(7),
                move |_| sink_inner.set(sink_inner.get() + 1),
                || {},
            );
            let _: i32 = s2.get();
        },
    );

    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| {
        s1.set(1);
        s2.set(1);
    });
    snap.apply().check();
    assert_eq!(
        notified.get(),
        0,
        "nested empty observation of the same scope removes it and outer drops its reads",
    );
    assert_eq!(
        Rc::strong_count(&notified),
        1,
        "callback captures are freed after nested empty removal",
    );
    assert!(
        !s1.as_state().has_subscribers() && !s2.as_state().has_subscribers(),
        "outer collected leases are dropped when the entry was removed during nesting",
    );
    assert_eq!(
        observer.debug_stats().scopes_len,
        0,
        "no zombie scope remains after nested empty removal",
    );
    observer.stop();
}

#[test]
fn snapshot_observer_two_applies_before_one_flush_notify_once_and_clear_suppresses_pending() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let s1 = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let s2 = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    type FlushTask = Rc<dyn Fn() + 'static>;
    let queued_tasks: Rc<RefCell<Vec<FlushTask>>> = Rc::new(RefCell::new(Vec::new()));
    let tasks_sink = Rc::clone(&queued_tasks);
    let observer = SnapshotStateObserver::new(move |task| tasks_sink.borrow_mut().push(task));
    observer.start();

    let notified: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    observe_pair(&observer, 1, &notified, &s1, &s2, PairRead::Both);
    observe_pair(&observer, 2, &notified, &s1, &s2, PairRead::First);

    apply_write(&s1, 1);
    apply_write(&s2, 1);

    assert_eq!(
        queued_tasks.borrow().len(),
        1,
        "two applies before flush schedule a single flush task",
    );

    observer.clear(&OrderScope(2));
    for task in std::mem::take(&mut *queued_tasks.borrow_mut()) {
        task();
    }
    assert_eq!(
        *notified.borrow(),
        vec![1],
        "scope named by two applies notifies once and cleared scope is skipped",
    );

    // Clearing the queued mark allows a subsequent apply to notify again.
    notified.borrow_mut().clear();
    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| s1.set(2));
    snap.apply().check();
    for task in std::mem::take(&mut *queued_tasks.borrow_mut()) {
        task();
    }
    assert_eq!(
        *notified.borrow(),
        vec![1],
        "queued mark resets before notify so subsequent applies notify again",
    );
    observer.stop();
}

#[test]
fn snapshot_observer_reobservation_replaces_payload_and_callbacks_through_public_api() {
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let state = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    let first_payload = Rc::new(String::from("first"));
    let second_payload = Rc::new(String::from("second"));
    let delivered: Rc<RefCell<Vec<(usize, String)>>> = Rc::new(RefCell::new(Vec::new()));
    let make_cb = |generation: usize| {
        let sink = Rc::clone(&delivered);
        move |scope: &PayloadScope| {
            sink.borrow_mut()
                .push((generation, scope.payload.as_str().to_owned()));
        }
    };

    observer.observe_reads(
        PayloadScope {
            key: 1,
            payload: Rc::clone(&first_payload),
        },
        make_cb(1),
        || {
            let _: i32 = state.get();
        },
    );
    observer.observe_reads(
        PayloadScope {
            key: 1,
            payload: Rc::clone(&second_payload),
        },
        make_cb(2),
        || {
            let _: i32 = state.get();
        },
    );
    assert_eq!(
        Rc::strong_count(&first_payload),
        1,
        "re-observing a scope drops the previous scope payload",
    );
    assert_eq!(
        Rc::strong_count(&second_payload),
        2,
        "re-observing a scope retains the replacement payload",
    );

    let write = |v| {
        let snap = snapshot_v2::take_mutable_snapshot(None, None);
        snap.enter(|| state.set(v));
        snap.apply().check();
    };
    write(1);

    let sink = Rc::clone(&delivered);
    observer.observe_reads(
        PayloadScope {
            key: 1,
            payload: Rc::clone(&second_payload),
        },
        move |scope| {
            sink.borrow_mut()
                .push((3, scope.payload.as_str().to_owned()));
        },
        || {
            let _: i32 = state.get();
        },
    );
    write(2);

    assert_eq!(
        *delivered.borrow(),
        vec![(2, "second".to_owned()), (3, "second".to_owned())],
        "same-type and distinct-type callback replacements deliver the latest payload and closure",
    );

    observer.clear_all();
    assert_eq!(
        Rc::strong_count(&second_payload),
        1,
        "clear_all releases retained scope payloads",
    );
    observer.stop();
}

#[test]
fn snapshot_observer_capture_free_callback_notifies_across_scopes_and_reobservation() {
    thread_local! {
        static CAPTURE_FREE_HITS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    }
    fn record_capture_free(scope: &OrderScope) {
        CAPTURE_FREE_HITS.with(|hits| hits.borrow_mut().push(scope.0));
    }

    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let state = OwnedMutableState::with_runtime(0_i32, runtime.handle());
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    CAPTURE_FREE_HITS.with(|hits| hits.borrow_mut().clear());
    observer.observe_reads(OrderScope(10), record_capture_free, || {
        let _: i32 = state.get();
    });
    observer.observe_reads(OrderScope(20), record_capture_free, || {
        let _: i32 = state.get();
    });
    observer.observe_reads(OrderScope(10), record_capture_free, || {
        let _: i32 = state.get();
    });
    apply_write(&state, 3);
    CAPTURE_FREE_HITS.with(|hits| {
        assert_eq!(
            *hits.borrow(),
            vec![10, 20],
            "capture-free callbacks notify every registered scope across re-observation",
        );
    });
    observer.clear_all();
    observer.stop();
}

#[test]
fn snapshot_observer_many_states_in_one_apply_notifies_every_scope_once() {
    const COUNT: usize = 1_000;
    let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
    let states: Vec<_> = (0..COUNT)
        .map(|_| OwnedMutableState::with_runtime(0_i32, runtime.handle()))
        .collect();
    let observer = SnapshotStateObserver::new(|task| task());
    observer.start();

    let hits = Rc::new(Cell::new(0_usize));
    for (scope, state) in states.iter().enumerate() {
        let sink = Rc::clone(&hits);
        observer.observe_reads(
            OrderScope(scope),
            move |_| sink.set(sink.get() + 1),
            || {
                let _: i32 = state.get();
            },
        );
    }

    let snap = snapshot_v2::take_mutable_snapshot(None, None);
    snap.enter(|| {
        for state in &states {
            state.set(1);
        }
    });
    snap.apply().check();
    assert_eq!(
        hits.get(),
        COUNT,
        "1,000-state apply notifies all 1,000 distinct scopes once",
    );
    observer.clear_all();
    observer.stop();
}
