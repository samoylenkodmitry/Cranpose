use super::*;

pub(crate) struct SumPolicy(fn());

impl SumPolicy {
    pub(crate) fn plain() -> Rc<Self> {
        Rc::new(Self(|| {}))
    }

    pub(crate) fn before_merge(check: fn()) -> Rc<Self> {
        Rc::new(Self(check))
    }
}

impl MutationPolicy<i32> for SumPolicy {
    fn equivalent(&self, a: &i32, b: &i32) -> bool {
        a == b
    }

    fn merge_boxed(
        &self,
        previous: &dyn Any,
        current: &dyn Any,
        applied: &dyn Any,
    ) -> Option<Box<dyn state::RecordValue>> {
        let check = self.0;
        state::box_typed_merge(previous, current, applied, |p: &i32, c, a| {
            check();
            Some((c - p) + (a - p) + p)
        })
    }
}

#[test]
fn snapshot_state_global_write_then_read() {
    let _guard = reset_snapshot_runtime();
    let state = SnapshotMutableState::new_in_rc(0, SumPolicy::plain());
    assert_eq!(state.get(), 0);
    state.set(1);
    assert_eq!(state.get(), 1);
}

#[test]
fn snapshot_state_global_equivalent_write_preserves_mutation_policy() {
    let _guard = reset_snapshot_runtime();
    let state = SnapshotMutableState::new_in_rc(0, SumPolicy::plain());
    let notifications = Rc::new(RefCell::new(Vec::new()));
    let notifications_for_observer = Rc::clone(&notifications);
    let _handle = snapshot_v2::register_apply_observer(Rc::new(move |modified, snapshot_id| {
        notifications_for_observer
            .borrow_mut()
            .push((modified.len(), snapshot_id));
    }));

    state.set(0);

    let notifications = notifications.borrow();
    assert_eq!(
        notifications.len(),
        0,
        "global equivalent writes must not notify apply observers"
    );
}

#[test]
fn snapshot_state_child_isolation_and_apply() {
    let _guard = reset_snapshot_runtime();
    let state = SnapshotMutableState::new_in_rc(0, SumPolicy::plain());

    let child = take_mutable_snapshot(None, None);
    child.enter(|| {
        state.set(2);
        assert_eq!(state.get(), 2);
    });

    assert_eq!(state.get(), 0);

    child.apply().check();
    assert_eq!(state.get(), 2);
}

#[test]
fn snapshot_state_concurrent_children_merge() {
    let _guard = reset_snapshot_runtime();
    let state = SnapshotMutableState::new_in_rc(0, SumPolicy::plain());

    let first = take_mutable_snapshot(None, None);
    let second = take_mutable_snapshot(None, None);

    first.enter(|| state.set(1));
    second.enter(|| state.set(2));

    first.apply().check();
    second.apply().check();
    assert_eq!(state.get(), 3);
}

#[test]
fn snapshot_state_child_apply_after_parent_history() {
    let _guard = reset_snapshot_runtime();
    let state = SnapshotMutableState::new_in_rc(0, SumPolicy::plain());

    for value in 1..=5 {
        state.set(value);
    }

    let child = take_mutable_snapshot(None, None);
    child.enter(|| state.set(42));

    child.apply().check();
    assert_eq!(state.get(), 42);
}

#[composable]
fn anchor_progress_content(toggle: MutableState<bool>, stats: MutableState<i32>) {
    let show_progress = toggle.value();
    with_current_composer(|composer| {
        composer.with_group(location_key(file!(), line!(), column!()), |composer| {
            if show_progress {
                composer.with_group(location_key(file!(), line!(), column!()), |composer| {
                    composer.emit_node(|| TestDummyNode);
                });
            }
        });
    });
    let _ = stats.value();
}

#[test]
fn stats_watchers_survive_conditional_toggle() {
    fn drain_all(composition: &mut Composition<MemoryApplier>) -> Result<(), NodeError> {
        loop {
            if !composition.process_invalid_scopes()? {
                break;
            }
        }
        Ok(())
    }

    let mut composition = test_composition();
    let runtime = composition.runtime_handle();
    let toggle = MutableState::with_runtime(true, runtime.clone());
    let stats = MutableState::with_runtime(0i32, runtime);

    let mut render = { move || anchor_progress_content(toggle, stats) };

    let key = location_key(file!(), line!(), column!());
    composition
        .render(key, &mut render)
        .expect("initial render");
    drain_all(&mut composition).expect("initial drain");
    assert!(
        stats.watcher_count() > 0,
        "initial render should register stats watcher"
    );

    toggle.set_value(false);
    composition
        .render(key, &mut render)
        .expect("render without progress");
    drain_all(&mut composition).expect("drain without progress");
    assert!(
        stats.watcher_count() > 0,
        "conditional removal should not drop stats watcher"
    );

    toggle.set_value(true);
    composition
        .render(key, &mut render)
        .expect("render with progress again");
    drain_all(&mut composition).expect("drain with progress");
    assert!(
        stats.watcher_count() > 0,
        "restoring progress should keep stats watcher"
    );
}

#[test]
fn state_write_prunes_dropped_watchers() {
    let runtime = TestRuntime::new();
    let handle = runtime.handle();
    let state = MutableState::with_runtime(0i32, handle.clone());
    let scope = RecomposeScope::new_for_test(handle);

    state.subscribe_scope_for_test(&scope);
    assert_eq!(state.watcher_count(), 1);

    drop(scope);
    state.set_value(1);

    assert_eq!(state.watcher_count(), 0);
}

#[test]
fn dead_watchers_never_outnumber_live_ones_by_much() {
    let runtime = TestRuntime::new();
    let handle = runtime.handle();
    let state = MutableState::with_runtime(0i32, handle.clone());
    let live: Vec<RecomposeScope> = (0..40)
        .map(|_| RecomposeScope::new_for_test(handle.clone()))
        .collect();
    for scope in &live {
        state.subscribe_scope_for_test(scope);
    }
    for _ in 0..1_000 {
        let passing = RecomposeScope::new_for_test(handle.clone());
        state.subscribe_scope_for_test(&passing);
    }
    assert!(
        state.watcher_count() <= 2 * live.len() + 1,
        "{} watchers for {} live readers",
        state.watcher_count(),
        live.len()
    );
    assert!(state.as_state().has_subscribers());
}

#[test]
fn a_reader_after_every_reader_died_subscribes_the_state_again() {
    let runtime = TestRuntime::new();
    let handle = runtime.handle();
    let state = MutableState::with_runtime(0i32, handle.clone());
    let notifications = counting_subscriber(state);
    let first = RecomposeScope::new_for_test(handle.clone());
    state.subscribe_scope_for_test(&first);
    assert_eq!(notifications.get(), 1);
    drop(first);

    let second = RecomposeScope::new_for_test(handle);
    state.subscribe_scope_for_test(&second);
    assert_eq!(notifications.get(), 2);
    assert_eq!(state.watcher_count(), 1);
}

/// Registers a subscriber callback on `state` that counts its runs.
fn counting_subscriber(state: MutableState<i32>) -> Rc<Cell<usize>> {
    let notifications = Rc::new(Cell::new(0));
    let notifications_for_callback = Rc::clone(&notifications);
    state.as_state().on_subscriber(move || {
        notifications_for_callback.set(notifications_for_callback.get() + 1);
    });
    notifications
}

#[test]
fn state_subscriber_callback_tracks_first_live_scope() {
    let runtime = TestRuntime::new();
    let handle = runtime.handle();
    let state = MutableState::with_runtime(0i32, handle);
    let notifications = counting_subscriber(state);
    let observer = SnapshotStateObserver::new(|callback| callback());

    observer.observe_reads(1usize, |_| {}, || state.get());
    assert_eq!(notifications.get(), 1);

    observer.observe_reads(2usize, |_| {}, || state.get());
    assert_eq!(notifications.get(), 1);

    observer.clear(&1usize);
    observer.clear(&2usize);
    assert!(!state.as_state().has_subscribers());

    observer.observe_reads(3usize, |_| {}, || state.get());
    assert_eq!(notifications.get(), 2);
}

/// A producer gated on `has_subscribers` (an infinite transition) stops for
/// a consumer that only polls the value from a frame effect, because no
/// snapshot observer ever sees that read. The hold is the polling consumer's
/// way to stay counted; the showcase app's starfield froze on a screen with
/// no draw-observed reader before it existed.
#[test]
fn a_subscription_hold_keeps_an_unobserved_state_subscribed() {
    let runtime = TestRuntime::new();
    let handle = runtime.handle();
    let state = MutableState::with_runtime(0i32, handle);
    assert!(!state.as_state().has_subscribers());

    let hold = state.as_state().subscription_hold();
    assert!(state.as_state().has_subscribers());

    let second = state.as_state().subscription_hold();
    drop(hold);
    assert!(state.as_state().has_subscribers());

    drop(second);
    assert!(!state.as_state().has_subscribers());
}

/// The hold also wakes a producer waiting for its first subscriber, through
/// the same callback channel a scope subscription uses.
#[test]
fn a_subscription_hold_fires_the_subscriber_callback() {
    let runtime = TestRuntime::new();
    let handle = runtime.handle();
    let state = MutableState::with_runtime(0i32, handle);
    let notifications = counting_subscriber(state);

    let hold = state.as_state().subscription_hold();
    assert_eq!(notifications.get(), 1);
    drop(hold);
}

#[composable]
fn subscriber_callback_reader(state: MutableState<i32>) {
    let _ = state.get();
}

#[test]
fn state_subscriber_callback_fires_once_for_a_composition_read() {
    let mut composition = test_composition();
    let state = MutableState::with_runtime(0i32, composition.runtime_handle());
    let notifications = counting_subscriber(state);

    composition
        .render(location_key(file!(), line!(), column!()), move || {
            subscriber_callback_reader(state);
        })
        .expect("composition read");
    assert_eq!(notifications.get(), 1);

    state.set(1);
    while composition
        .process_invalid_scopes()
        .expect("process state invalidation")
    {}
    assert_eq!(notifications.get(), 1);
}

#[test]
fn state_subscriber_callback_treats_scope_and_read_observers_as_one_subscription() {
    let runtime = TestRuntime::new();
    let state = MutableState::with_runtime(0i32, runtime.handle());
    let notifications = counting_subscriber(state);

    let observer = SnapshotStateObserver::new(|callback| callback());
    observer.observe_reads(1usize, |_| {}, || state.get());
    let scope = RecomposeScope::new_for_test(runtime.handle());
    state.subscribe_scope_for_test(&scope);
    observer.clear(&1usize);
    observer.observe_reads(2usize, |_| {}, || state.get());

    assert_eq!(notifications.get(), 1);
}

#[test]
fn a_subscriber_callback_fires_without_the_caller_keeping_it() {
    let runtime = TestRuntime::new();
    let state = MutableState::with_runtime(0i32, runtime.handle());
    let notifications = counting_subscriber(state);

    let observer = SnapshotStateObserver::new(|callback| callback());
    observer.observe_reads(1usize, |_| {}, || state.get());

    assert_eq!(notifications.get(), 1);
}

#[test]
fn a_released_state_drops_its_subscriber_callbacks() {
    let runtime = TestRuntime::new();
    let state = OwnedMutableState::with_runtime(0i32, runtime.handle());
    let captured = Rc::new(());
    let captured_weak = Rc::downgrade(&captured);
    state.as_state().on_subscriber(move || {
        let _ = &captured;
    });
    assert!(captured_weak.upgrade().is_some());

    drop(state);

    assert!(captured_weak.upgrade().is_none());
}

#[test]
fn state_subscriber_callback_keeps_reentrant_registration() {
    let runtime = TestRuntime::new();
    let state = MutableState::with_runtime(0i32, runtime.handle());
    let nested_notifications = Rc::new(Cell::new(0));
    let nested_for_callback = Rc::clone(&nested_notifications);
    let registered = Cell::new(false);
    state.as_state().on_subscriber(move || {
        if !registered.replace(true) {
            let nested = Rc::clone(&nested_for_callback);
            state
                .as_state()
                .on_subscriber(move || nested.set(nested.get() + 1));
        }
    });
    let observer = SnapshotStateObserver::new(|callback| callback());

    observer.observe_reads(1usize, |_| {}, || state.get());
    assert_eq!(nested_notifications.get(), 1);
    observer.clear(&1usize);

    observer.observe_reads(2usize, |_| {}, || state.get());
    assert_eq!(nested_notifications.get(), 2);
}

#[test]
fn dropping_scope_unregisters_watchers_without_global_prune() {
    let runtime = TestRuntime::new();
    let handle = runtime.handle();
    let state = MutableState::with_runtime(0i32, handle.clone());

    let scopes: Vec<_> = (0..1024)
        .map(|_| {
            let scope = RecomposeScope::new_for_test(handle.clone());
            state.subscribe_scope_for_test(&scope);
            scope
        })
        .collect();

    assert_eq!(state.watcher_count(), scopes.len());
    assert!(
        state.watcher_capacity() >= scopes.len(),
        "watcher capacity should reflect the retained subscriptions"
    );

    drop(scopes);

    assert_eq!(state.watcher_count(), 0);
    assert!(
        state.watcher_capacity() <= 32,
        "watcher capacity should shrink after scope drop cleanup; got {}",
        state.watcher_capacity()
    );
}

#[test]
fn dropping_scope_after_state_release_is_a_noop() {
    let runtime = TestRuntime::new();
    let handle = runtime.handle();
    let scope = RecomposeScope::new_for_test(handle.clone());
    let state = OwnedMutableState::with_runtime(0i32, handle);

    state.handle().subscribe_scope_for_test(&scope);
    drop(state);
    drop(scope);
}
