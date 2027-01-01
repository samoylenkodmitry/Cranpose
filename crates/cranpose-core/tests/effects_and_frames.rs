use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use cranpose_core::{
    CollectEvents, Composition, EventChannel, MemoryApplier, composer_context::current_composer,
    delay, derivedStateOf, launchBlocking, location_key, mutableStateOf, remember,
    rememberCoroutineScope, rememberEventStream,
};

fn composition() -> Composition<MemoryApplier> {
    Composition::new(MemoryApplier::new())
}

fn pump_until(composition: &mut Composition<MemoryApplier>, done: impl Fn() -> bool) -> bool {
    let runtime = composition.runtime_handle();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        runtime.drain_ui();
        if done() {
            return true;
        }
        std::thread::yield_now();
    }
    done()
}

#[test]
fn derived_state_recomputes_from_the_state_it_reads() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let source = mutableStateOf(2u32);
    let seen = Rc::new(RefCell::new(Vec::new()));

    let render = |composition: &mut Composition<MemoryApplier>| {
        let sink = Rc::clone(&seen);
        composition
            .render(key, move || {
                let doubled = derivedStateOf(move || source.get() * 2);
                sink.borrow_mut().push(doubled.get());
            })
            .expect("render succeeds");
    };

    render(&mut composition);
    source.set(5);
    render(&mut composition);

    assert_eq!(
        *seen.borrow(),
        vec![4, 10],
        "the derived value did not follow its source"
    );
}

#[test]
fn a_coroutine_scope_launches_work_onto_the_runtime_and_survives_recomposition() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let ran = Rc::new(Cell::new(0usize));

    for _ in 0..2 {
        let flag = Rc::clone(&ran);
        composition
            .render(key, move || {
                let scope = rememberCoroutineScope();
                let flag = Rc::clone(&flag);
                scope.launch(async move { flag.set(flag.get() + 1) });
            })
            .expect("render succeeds");
    }

    assert!(
        pump_until(&mut composition, || ran.get() == 2),
        "the scope delivered {} of two launches",
        ran.get()
    );
}

// Under Emscripten no timer thread or browser timer wakes a delay; the host
// that drains the runtime does.
#[test]
fn a_delay_resolves_while_the_host_drains_the_runtime() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let woke = Rc::new(Cell::new(false));
    let flag = Rc::clone(&woke);
    composition
        .render(key, move || {
            let scope = rememberCoroutineScope();
            let flag = Rc::clone(&flag);
            scope.launch(async move {
                delay(Duration::from_millis(20)).await;
                flag.set(true);
            });
        })
        .expect("render succeeds");

    assert!(
        pump_until(&mut composition, || woke.get()),
        "the delay never resolved"
    );
}

#[test]
fn collect_events_delivers_every_event_the_stream_carries() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let channel: EventChannel<u32> = EventChannel::new();
    let collected = Rc::new(RefCell::new(Vec::new()));

    let stream = channel.stream();
    let sink = Rc::clone(&collected);
    composition
        .render(key, move || {
            let stream = stream.clone();
            let sink = Rc::clone(&sink);
            CollectEvents(stream, (), move |event| sink.borrow_mut().push(event));
        })
        .expect("render succeeds");

    channel.send(1);
    channel.send(2);
    channel.send(3);

    assert!(
        pump_until(&mut composition, || collected.borrow().len() == 3),
        "the collector saw {:?} rather than three events",
        collected.borrow()
    );
    assert_eq!(*collected.borrow(), vec![1, 2, 3]);
}

type PlatformObserver = Arc<dyn Fn(u32) + Send + Sync>;

#[derive(Clone, Default)]
struct PlatformService {
    observers: Arc<Mutex<Vec<(u64, PlatformObserver)>>>,
    next_id: Arc<AtomicU64>,
}

struct PlatformRegistration {
    service: PlatformService,
    id: u64,
}

impl Drop for PlatformRegistration {
    fn drop(&mut self) {
        self.service
            .observers
            .lock()
            .expect("observer registry")
            .retain(|(id, _)| *id != self.id);
    }
}

impl PlatformService {
    fn observe(&self, observer: impl Fn(u32) + Send + Sync + 'static) -> PlatformRegistration {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.observers
            .lock()
            .expect("observer registry")
            .push((id, Arc::new(observer)));
        PlatformRegistration {
            service: self.clone(),
            id,
        }
    }

    fn publish(&self, event: u32) {
        let observers: Vec<_> = self
            .observers
            .lock()
            .expect("observer registry")
            .iter()
            .map(|(_, observer)| Arc::clone(observer))
            .collect();
        for observer in observers {
            observer(event);
        }
    }

    fn observer_count(&self) -> usize {
        self.observers.lock().expect("observer registry").len()
    }
}

#[test]
fn two_event_streams_in_one_composable_each_deliver_exactly_once() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let shares = PlatformService::default();
    let pressure = PlatformService::default();
    let tick = mutableStateOf(0u32);
    let seen_shares = Rc::new(RefCell::new(Vec::new()));
    let seen_pressure = Rc::new(RefCell::new(Vec::new()));

    let render = |composition: &mut Composition<MemoryApplier>| {
        let shares = shares.clone();
        let pressure = pressure.clone();
        let share_sink = Rc::clone(&seen_shares);
        let pressure_sink = Rc::clone(&seen_pressure);
        composition
            .render(key, move || {
                let _: u32 = tick.get();
                let shares = shares.clone();
                let pressure = pressure.clone();
                let share_sink = Rc::clone(&share_sink);
                let pressure_sink = Rc::clone(&pressure_sink);
                let share_stream =
                    rememberEventStream((), move |sender| shares.observe(move |e| sender.send(e)));
                CollectEvents(share_stream, (), move |event| {
                    share_sink.borrow_mut().push(event);
                });
                let pressure_stream = rememberEventStream((), move |sender| {
                    pressure.observe(move |e| sender.send(e))
                });
                CollectEvents(pressure_stream, (), move |event| {
                    pressure_sink.borrow_mut().push(event);
                });
            })
            .expect("render succeeds");
    };

    render(&mut composition);
    assert_eq!(shares.observer_count(), 1, "one subscription per stream");
    assert_eq!(pressure.observer_count(), 1, "one subscription per stream");

    pressure.publish(10);
    assert!(
        pump_until(&mut composition, || !seen_pressure.borrow().is_empty()),
        "the pressure event never arrived"
    );
    assert_eq!(
        *seen_pressure.borrow(),
        vec![10],
        "one publish must deliver exactly once"
    );
    assert!(
        seen_shares.borrow().is_empty(),
        "the share collector saw another service's events: {:?}",
        seen_shares.borrow()
    );

    tick.set(1);
    render(&mut composition);
    assert_eq!(
        shares.observer_count(),
        1,
        "recomposition duplicated the share subscription"
    );
    assert_eq!(
        pressure.observer_count(),
        1,
        "recomposition duplicated the pressure subscription"
    );

    pressure.publish(20);
    shares.publish(7);
    assert!(
        pump_until(&mut composition, || seen_pressure.borrow().len() >= 2
            && !seen_shares.borrow().is_empty()),
        "events stopped arriving after recomposition: pressure {:?}, shares {:?}",
        seen_pressure.borrow(),
        seen_shares.borrow()
    );
    assert_eq!(
        *seen_pressure.borrow(),
        vec![10, 20],
        "one publish must deliver exactly once after recomposition"
    );
    assert_eq!(
        *seen_shares.borrow(),
        vec![7],
        "one publish must deliver exactly once after recomposition"
    );
}

#[test]
fn a_stream_mounting_later_does_not_steal_an_existing_streams_identity() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let banner = PlatformService::default();
    let shares = PlatformService::default();
    let pressure = PlatformService::default();
    let show_banner = mutableStateOf(false);
    let seen_banner = Rc::new(RefCell::new(Vec::new()));
    let seen_shares = Rc::new(RefCell::new(Vec::new()));
    let seen_pressure = Rc::new(RefCell::new(Vec::new()));

    let render = |composition: &mut Composition<MemoryApplier>| {
        let banner = banner.clone();
        let shares = shares.clone();
        let pressure = pressure.clone();
        let banner_sink = Rc::clone(&seen_banner);
        let share_sink = Rc::clone(&seen_shares);
        let pressure_sink = Rc::clone(&seen_pressure);
        composition
            .render(key, move || {
                if show_banner.get() {
                    let banner = banner.clone();
                    let banner_sink = Rc::clone(&banner_sink);
                    let stream = rememberEventStream((), move |sender| {
                        banner.observe(move |e| sender.send(e))
                    });
                    CollectEvents(stream, (), move |event| {
                        banner_sink.borrow_mut().push(event);
                    });
                }
                let shares = shares.clone();
                let share_sink = Rc::clone(&share_sink);
                let share_stream =
                    rememberEventStream((), move |sender| shares.observe(move |e| sender.send(e)));
                CollectEvents(share_stream, (), move |event| {
                    share_sink.borrow_mut().push(event);
                });
                let pressure = pressure.clone();
                let pressure_sink = Rc::clone(&pressure_sink);
                let pressure_stream = rememberEventStream((), move |sender| {
                    pressure.observe(move |e| sender.send(e))
                });
                CollectEvents(pressure_stream, (), move |event| {
                    pressure_sink.borrow_mut().push(event);
                });
            })
            .expect("render succeeds");
    };

    render(&mut composition);
    show_banner.set(true);
    render(&mut composition);

    assert_eq!(
        banner.observer_count(),
        1,
        "the banner stream never subscribed to its service"
    );
    assert_eq!(shares.observer_count(), 1, "one subscription per stream");
    assert_eq!(pressure.observer_count(), 1, "one subscription per stream");

    banner.publish(1);
    shares.publish(2);
    pressure.publish(3);
    assert!(
        pump_until(&mut composition, || !seen_banner.borrow().is_empty()
            && !seen_shares.borrow().is_empty()
            && !seen_pressure.borrow().is_empty()),
        "an event never arrived: banner {:?}, shares {:?}, pressure {:?}",
        seen_banner.borrow(),
        seen_shares.borrow(),
        seen_pressure.borrow()
    );
    assert_eq!(
        *seen_banner.borrow(),
        vec![1],
        "one banner publish must deliver exactly once"
    );
    assert_eq!(
        *seen_shares.borrow(),
        vec![2],
        "one share publish must deliver exactly once"
    );
    assert_eq!(
        *seen_pressure.borrow(),
        vec![3],
        "one pressure publish must deliver exactly once"
    );
}

#[test]
fn blocking_work_runs_off_the_ui_thread_and_reports_back_on_it() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let worker_thread = Arc::new(Mutex::new(None));
    let reported = Rc::new(Cell::new(0u32));

    let thread_sink = Arc::clone(&worker_thread);
    let ui_sink = Rc::clone(&reported);
    let ui_thread = std::thread::current().id();
    composition
        .render(key, move || {
            let thread_sink = Arc::clone(&thread_sink);
            let ui_sink = Rc::clone(&ui_sink);
            remember(move || {
                launchBlocking(
                    move || {
                        *thread_sink.lock().expect("worker thread id") =
                            Some(std::thread::current().id());
                        21u32 * 2
                    },
                    move |answer| ui_sink.set(answer.expect("blocking work succeeds")),
                )
                .expect("blocking work admitted");
            })
            .with(|()| ());
        })
        .expect("render succeeds");

    assert!(
        pump_until(&mut composition, || reported.get() != 0),
        "the blocking work never reported back"
    );
    assert_eq!(reported.get(), 42);
    assert_ne!(
        worker_thread
            .lock()
            .expect("worker thread id")
            .expect("ran"),
        ui_thread,
        "blocking work ran on the thread it was supposed to keep free"
    );
}

#[test]
fn the_current_composer_is_only_reachable_from_inside_a_composition() {
    assert!(
        current_composer().is_none(),
        "a composer was handed out with no composition running"
    );

    let mut composition = composition();
    let inside = Rc::new(Cell::new(false));
    let flag = Rc::clone(&inside);
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            flag.set(current_composer().is_some());
        })
        .expect("render succeeds");
    assert!(inside.get(), "no composer was reachable while composing");

    assert!(
        current_composer().is_none(),
        "the composer outlived the render that installed it"
    );
}

#[test]
fn produced_state_starts_at_its_initial_value_and_takes_what_the_producer_publishes() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let seen = Rc::new(RefCell::new(Vec::new()));

    let render = |composition: &mut Composition<MemoryApplier>| {
        let sink = Rc::clone(&seen);
        composition
            .render(key, move || {
                let sink = Rc::clone(&sink);
                let value = cranpose_core::produceState(0u32, (), async move |scope| {
                    scope.set(1);
                    scope.set(2);
                });
                sink.borrow_mut().push(value.get());
            })
            .expect("render succeeds");
    };

    render(&mut composition);
    assert_eq!(*seen.borrow(), vec![0]);

    let runtime = composition.runtime_handle();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && seen.borrow().last() != Some(&2) {
        runtime.drain_ui();
        render(&mut composition);
    }
    assert_eq!(
        seen.borrow().last(),
        Some(&2),
        "the producer's last value never reached the state: {:?}",
        seen.borrow()
    );
}

/// What a composable that reads a derived state does, spelled out the way
/// `#[composable]` expands it: a group whose recompose callback runs the body
/// again.
fn derived_reader(
    source: cranpose_core::MutableState<u32>,
    reads: &Rc<Cell<u32>>,
    seen: &Rc<RefCell<Vec<bool>>>,
) {
    fn body(
        source: cranpose_core::MutableState<u32>,
        reads: &Rc<Cell<u32>>,
        seen: &Rc<RefCell<Vec<bool>>>,
    ) {
        let big = derivedStateOf(move || source.get() >= 10);
        reads.set(reads.get() + 1);
        seen.borrow_mut().push(big.get());
    }
    let key = location_key(file!(), line!(), column!());
    cranpose_core::with_current_composer(|composer| {
        composer.with_group(key, |composer| {
            let (again_reads, again_seen) = (Rc::clone(reads), Rc::clone(seen));
            composer.set_recompose_callback(move |_| body(source, &again_reads, &again_seen));
            body(source, reads, seen);
        });
    });
}

#[test]
fn a_derived_state_recomposes_its_readers_only_when_its_value_changes() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let source = mutableStateOf(1u32);
    let reads = Rc::new(Cell::new(0u32));
    let seen = Rc::new(RefCell::new(Vec::new()));
    {
        let reads = Rc::clone(&reads);
        let seen = Rc::clone(&seen);
        composition
            .render(key, move || {
                derived_reader(source, &reads, &seen);
            })
            .expect("render succeeds");
    }
    assert_eq!(reads.get(), 1);

    for value in [2, 3, 4, 5] {
        source.set(value);
        let changed = composition
            .process_invalid_scopes()
            .expect("recomposition succeeds");
        assert!(
            !changed,
            "recomputing an unchanged derived value changes nothing"
        );
    }
    assert_eq!(
        reads.get(),
        1,
        "a source change that leaves the derived value alone must not recompose its reader"
    );

    source.set(12);
    let changed = composition
        .process_invalid_scopes()
        .expect("recomposition succeeds");
    assert!(changed, "a changed derived value recomposes");
    assert_eq!(
        reads.get(),
        2,
        "a changed derived value recomposes its reader"
    );
    assert_eq!(*seen.borrow(), vec![false, true]);
}

/// Composes a reader of `derivedStateOf(source >= 10)`, `source` starting at
/// 2, and hands the derived state out for reads from outside the
/// composition.
fn held_derived_reader() -> (
    Composition<MemoryApplier>,
    cranpose_core::MutableState<u32>,
    cranpose_core::State<bool>,
    Rc<Cell<u32>>,
) {
    fn body(
        source: cranpose_core::MutableState<u32>,
        reads: &Rc<Cell<u32>>,
        held: &Rc<Cell<Option<cranpose_core::State<bool>>>>,
    ) {
        let big = derivedStateOf(move || source.get() >= 10);
        held.set(Some(big));
        reads.set(reads.get() + 1);
        let _: bool = big.get();
    }
    let mut composition = composition();
    let source = mutableStateOf(2u32);
    let key = location_key(file!(), line!(), column!());
    let reads = Rc::new(Cell::new(0u32));
    let held = Rc::new(Cell::new(None));
    {
        let (reads, held) = (Rc::clone(&reads), Rc::clone(&held));
        composition
            .render(key, move || {
                let (reads, held) = (Rc::clone(&reads), Rc::clone(&held));
                cranpose_core::with_current_composer(|composer| {
                    composer.with_group(key, |composer| {
                        let (again_reads, again_held) = (Rc::clone(&reads), Rc::clone(&held));
                        composer.set_recompose_callback(move |_| {
                            body(source, &again_reads, &again_held);
                        });
                        body(source, &reads, &held);
                    });
                });
            })
            .expect("render succeeds");
    }
    let big = held.get().expect("the composition made the derived state");
    (composition, source, big, reads)
}

#[test]
fn a_derived_state_read_right_after_a_write_sees_the_new_value() {
    let (mut composition, source, big, _) = held_derived_reader();
    assert!(!big.get());

    source.set(12);
    assert!(
        big.get(),
        "a read between a write and the next recomposition derives the value again"
    );
    assert_eq!(big.try_value(), Some(true));
    source.set(3);
    assert!(!big.get_non_reactive(), "every later write is seen too");

    composition
        .process_invalid_scopes()
        .expect("recomposition succeeds");
    assert!(!big.get());
}

#[test]
fn an_early_read_of_a_derived_state_still_recomposes_readers_only_on_a_change() {
    let (mut composition, source, big, reads) = held_derived_reader();
    assert_eq!(reads.get(), 1);

    source.set(5);
    assert!(!big.get());
    composition
        .process_invalid_scopes()
        .expect("recomposition succeeds");
    assert_eq!(reads.get(), 1, "an unchanged value recomposes no reader");

    source.set(12);
    assert!(big.get());
    composition
        .process_invalid_scopes()
        .expect("recomposition succeeds");
    assert_eq!(
        reads.get(),
        2,
        "a changed value read early still recomposes its reader"
    );
}

#[cranpose_macros::composable]
fn EffectRow(count: cranpose_core::MutableState<usize>, log: Rc<RefCell<Vec<String>>>) {
    for index in 0..count.value() {
        let log = Rc::clone(&log);
        cranpose_core::DisposableEffect(index, move |scope| {
            log.borrow_mut().push(format!("start {index}"));
            scope.on_dispose(move || log.borrow_mut().push(format!("stop {index}")))
        });
    }
}

#[test]
fn effects_written_once_in_a_loop_each_keep_their_place() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let count = mutableStateOf(3usize);
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut content = {
        let log = Rc::clone(&log);
        move || EffectRow(count, Rc::clone(&log))
    };
    composition.render(key, &mut content).expect("first render");
    assert_eq!(*log.borrow(), ["start 0", "start 1", "start 2"]);

    log.borrow_mut().clear();
    count.set(2);
    composition
        .reconcile(key, &mut content)
        .expect("one fewer effect");
    assert_eq!(
        *log.borrow(),
        ["stop 2"],
        "only the effect that left stops; the others keep running"
    );
}

#[test]
fn effects_that_leave_together_stop_from_the_last() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let count = mutableStateOf(5usize);
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut content = {
        let log = Rc::clone(&log);
        move || EffectRow(count, Rc::clone(&log))
    };
    composition.render(key, &mut content).expect("first render");

    log.borrow_mut().clear();
    count.set(1);
    composition
        .reconcile(key, &mut content)
        .expect("four fewer effects");
    assert_eq!(*log.borrow(), ["stop 4", "stop 3", "stop 2", "stop 1"]);
}

// A reader of `derivedStateOf(source / 10)` that counts the derivations,
// spelled out as `#[composable]` expands it.
fn counting_derived_reader(
    source: cranpose_core::MutableState<u32>,
    derives: &Rc<Cell<u32>>,
    seen: &Rc<RefCell<Vec<u32>>>,
) {
    fn body(
        source: cranpose_core::MutableState<u32>,
        derives: &Rc<Cell<u32>>,
        seen: &Rc<RefCell<Vec<u32>>>,
    ) {
        let derives_in = Rc::clone(derives);
        let tens = derivedStateOf(move || {
            derives_in.set(derives_in.get() + 1);
            source.get() / 10
        });
        seen.borrow_mut().push(tens.get());
    }
    let key = location_key(file!(), line!(), column!());
    cranpose_core::with_current_composer(|composer| {
        composer.with_group(key, |composer| {
            let (again_derives, again_seen) = (Rc::clone(derives), Rc::clone(seen));
            composer.set_recompose_callback(move |_| body(source, &again_derives, &again_seen));
            body(source, derives, seen);
        });
    });
}

#[test]
fn a_reader_that_recomposes_for_a_new_derived_value_derives_it_once() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let source = mutableStateOf(5u32);
    let derives = Rc::new(Cell::new(0u32));
    let seen = Rc::new(RefCell::new(Vec::new()));
    {
        let (derives, seen) = (Rc::clone(&derives), Rc::clone(&seen));
        composition
            .render(key, move || {
                counting_derived_reader(source, &derives, &seen);
            })
            .expect("render succeeds");
    }
    assert_eq!(derives.get(), 1);

    for value in [15, 25] {
        source.set(value);
        while composition
            .process_invalid_scopes()
            .expect("recomposition succeeds")
        {}
    }
    assert_eq!(
        *seen.borrow(),
        vec![0, 1, 2],
        "the derivation keeps the states it read"
    );
    assert_eq!(
        derives.get(),
        3,
        "the reader that runs again for the new value passes the same closure: one derivation a change"
    );
}

// A parent that reads `offset` and passes it to a child whose
// `derivedStateOf` captures it, spelled out as `#[composable]` expands
// both.
fn offset_parent(
    offset: cranpose_core::MutableState<u32>,
    source: cranpose_core::MutableState<u32>,
    seen: &Rc<RefCell<Vec<u32>>>,
) {
    fn child(offset: u32, source: cranpose_core::MutableState<u32>, seen: &Rc<RefCell<Vec<u32>>>) {
        fn body(
            offset: u32,
            source: cranpose_core::MutableState<u32>,
            seen: &Rc<RefCell<Vec<u32>>>,
        ) {
            let shifted = derivedStateOf(move || source.get() / 10 + offset);
            seen.borrow_mut().push(shifted.get());
        }
        let key = location_key(file!(), line!(), column!());
        cranpose_core::with_current_composer(|composer| {
            composer.with_group(key, |composer| {
                let again_seen = Rc::clone(seen);
                composer.set_recompose_callback(move |_| body(offset, source, &again_seen));
                body(offset, source, seen);
            });
        });
    }
    fn body(
        offset: cranpose_core::MutableState<u32>,
        source: cranpose_core::MutableState<u32>,
        seen: &Rc<RefCell<Vec<u32>>>,
    ) {
        child(offset.get(), source, seen);
    }
    let key = location_key(file!(), line!(), column!());
    cranpose_core::with_current_composer(|composer| {
        composer.with_group(key, |composer| {
            let again_seen = Rc::clone(seen);
            composer.set_recompose_callback(move |_| body(offset, source, &again_seen));
            body(offset, source, seen);
        });
    });
}

#[test]
fn a_derived_state_takes_the_argument_its_parent_passes_in_the_frame_its_value_changed() {
    let mut composition = composition();
    let key = location_key(file!(), line!(), column!());
    let (offset, source) = (mutableStateOf(0u32), mutableStateOf(5u32));
    let seen = Rc::new(RefCell::new(Vec::new()));
    {
        let seen = Rc::clone(&seen);
        composition
            .render(key, move || offset_parent(offset, source, &seen))
            .expect("render succeeds");
    }
    assert_eq!(*seen.borrow(), vec![0]);

    source.set(15);
    offset.set(100);
    while composition
        .process_invalid_scopes()
        .expect("recomposition succeeds")
    {}
    assert_eq!(
        seen.borrow().last(),
        Some(&101),
        "the child's new closure, with the offset its parent passed, derives the value: {:?}",
        seen.borrow()
    );
}

#[test]
fn mixed_ordinary_and_deadline_frame_callbacks_keep_registration_order_across_cancellation() {
    let runtime = cranpose_core::Runtime::new(cranpose_core::scheduler_ref(
        cranpose_core::DefaultScheduler,
    ));
    let handle = runtime.handle();
    let order = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let push = |tag: &'static str| {
        let order = Rc::clone(&order);
        move |_: u64| order.borrow_mut().push(tag)
    };

    let _far = handle.register_frame_callback_at(500_000_000, push("far"));
    let _near_a = handle.register_frame_callback_at(200_000_000, push("near_a"));
    let _ord_1 = handle.register_frame_callback(push("ord_1"));
    let cancelled_mid = handle
        .register_frame_callback_at(200_000_000, push("cancelled_mid"))
        .expect("runtime alive");
    let _near_b = handle.register_frame_callback_at(200_000_000, push("near_b"));
    let _near_c = handle.register_frame_callback_at(200_000_000, push("near_c"));
    let _ord_2 = handle.register_frame_callback(push("ord_2"));

    // Cancelling an entry with two later deadlines exposes any `swap_remove` reorder.
    handle.cancel_frame_callback(cancelled_mid);

    handle.drain_frame_callbacks(100_000_000);
    assert_eq!(*order.borrow(), vec!["ord_1", "ord_2"]);
    assert!(handle.has_transient_frame_callbacks());

    // An earlier deadline that becomes due must run before an ordinary callback registered later,
    // and can cancel that later ordinary callback before it runs.
    let doomed_slot: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
    let doomed_for_deadline = Rc::clone(&doomed_slot);
    let cancel_handle = handle.clone();
    let order_for_canceller = Rc::clone(&order);
    let _near_canceller = handle.register_frame_callback_at(200_000_000, move |_| {
        order_for_canceller.borrow_mut().push("near_canceller");
        if let Some(id) = doomed_for_deadline.get() {
            cancel_handle.cancel_frame_callback(id);
        }
    });
    let doomed_id = handle
        .register_frame_callback(push("doomed_ord"))
        .expect("runtime alive");
    doomed_slot.set(Some(doomed_id));
    let _ord_3 = handle.register_frame_callback(push("ord_3"));

    handle.drain_frame_callbacks(200_000_000);
    assert_eq!(
        *order.borrow(),
        vec![
            "ord_1",
            "ord_2",
            "near_a",
            "near_b",
            "near_c",
            "near_canceller",
            "ord_3"
        ]
    );
    assert!(handle.has_transient_frame_callbacks());

    handle.drain_frame_callbacks(500_000_000);
    assert_eq!(
        *order.borrow(),
        vec![
            "ord_1",
            "ord_2",
            "near_a",
            "near_b",
            "near_c",
            "near_canceller",
            "ord_3",
            "far"
        ]
    );
    assert!(!handle.has_transient_frame_callbacks());
}

#[test]
fn a_cancelled_frame_callback_never_runs_and_all_others_do() {
    let runtime = cranpose_core::Runtime::new(cranpose_core::scheduler_ref(
        cranpose_core::DefaultScheduler,
    ));
    let handle = runtime.handle();
    let ran = Rc::new(RefCell::new(Vec::<u64>::new()));
    let note = |callback: u64| {
        let ran = Rc::clone(&ran);
        move |_: u64| ran.borrow_mut().push(callback)
    };
    let cancelled_in_drain = Rc::new(RefCell::new(Vec::<u64>::new()));
    let _canceller: Option<u64> = handle.register_frame_callback_at(200, {
        let (handle, cancelled) = (handle.clone(), Rc::clone(&cancelled_in_drain));
        move |_| {
            for id in cancelled.take() {
                handle.cancel_frame_callback(id);
            }
        }
    });
    // The deadlines fall in the reverse of the order of their registration.
    let waiting: Vec<u64> = (0..8_u64)
        .map(|callback| {
            handle
                .register_frame_callback_at(900 - 100 * callback, note(callback))
                .expect("runtime alive")
        })
        .collect();
    let next_frame: Vec<u64> = (10..18_u64)
        .map(|callback| {
            handle
                .register_frame_callback(note(callback))
                .expect("runtime alive")
        })
        .collect();
    for cancelled in [
        waiting[0],
        waiting[3],
        next_frame[0],
        next_frame[5],
        next_frame[1],
    ] {
        handle.cancel_frame_callback(cancelled);
    }
    handle.drain_frame_callbacks(50);
    assert_eq!(*ran.borrow(), [12, 13, 14, 16, 17]);

    // One of these is due in the drain that cancels it, the other waits.
    cancelled_in_drain.replace(vec![waiting[7], waiting[1]]);
    for frame in [250, 450, 650, 850, 950] {
        handle.drain_frame_callbacks(frame);
    }
    assert_eq!(*ran.borrow(), [12, 13, 14, 16, 17, 5, 6, 4, 2]);
    assert!(!handle.has_transient_frame_callbacks());
}
