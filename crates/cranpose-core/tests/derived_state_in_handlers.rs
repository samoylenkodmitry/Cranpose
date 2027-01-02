// A derived state read in an event handler, whose writes wait for the end of
// the handler: the read follows them, as in Compose.

use std::{
    cell::{Cell, RefCell},
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

use cranpose_core::{
    Composition, MemoryApplier, MutableState, SnapshotStateObserver, State, derivedStateOf,
    location_key, mutableStateOf, run_in_mutable_snapshot, snapshot_v2::take_mutable_snapshot,
};

fn composition() -> Composition<MemoryApplier> {
    Composition::new(MemoryApplier::new())
}

fn recompose(composition: &mut Composition<MemoryApplier>) {
    composition
        .process_invalid_scopes()
        .expect("recomposition succeeds");
}

fn handle<T>(block: impl FnOnce() -> T) -> T {
    run_in_mutable_snapshot(block).expect("the handler's writes apply")
}

fn fail(block: impl FnOnce()) {
    let failed = catch_unwind(AssertUnwindSafe(|| {
        run_in_mutable_snapshot(|| {
            block();
            std::panic::resume_unwind(Box::new("the handler fails"));
        })
    }));
    assert!(failed.is_err(), "the handler ends with its panic");
}

// The state that a composable's body derives from `source`, and the values
// that the body showed.
fn derive_in_a_body(
    composition: &mut Composition<MemoryApplier>,
    source: MutableState<u32>,
) -> (State<u32>, Rc<RefCell<Vec<u32>>>) {
    let handed: Rc<Cell<Option<State<u32>>>> = Rc::default();
    let shown: Rc<RefCell<Vec<u32>>> = Rc::default();
    let (hand, seen) = (Rc::clone(&handed), Rc::clone(&shown));
    let body: Rc<dyn Fn()> = Rc::new(move || {
        let doubled = derivedStateOf(move || source.get() * 2);
        seen.borrow_mut().push(doubled.get());
        hand.set(Some(doubled));
    });
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            cranpose_core::with_current_composer(|composer| {
                composer.with_group(location_key(file!(), line!(), column!()), |composer| {
                    let again = Rc::clone(&body);
                    composer.set_recompose_callback(move |_| again());
                    body();
                });
            });
        })
        .expect("render succeeds");
    (handed.get().expect("the body derives its state"), shown)
}

#[test]
fn a_read_after_each_write_of_a_handler_sees_it() {
    let _composition = composition();
    let source = mutableStateOf(1u32);
    let doubled = derivedStateOf(move || source.get() * 2);
    let read = handle(|| {
        source.set(5);
        let first = doubled.get();
        source.set(7);
        (first, doubled.get())
    });
    assert_eq!(read, (10, 14));
    assert_eq!(
        doubled.get(),
        14,
        "the value stays once the handler is over"
    );
}

#[test]
fn a_state_derived_in_a_body_follows_a_handler() {
    let mut composition = composition();
    let source = mutableStateOf(1u32);
    let (doubled, shown) = derive_in_a_body(&mut composition, source);
    let read = handle(|| {
        source.set(5);
        let first = doubled.get();
        source.set(7);
        (first, doubled.get())
    });
    assert_eq!(read, (10, 14));
    recompose(&mut composition);
    assert_eq!(*shown.borrow(), [2, 14]);
    source.set(8);
    recompose(&mut composition);
    assert_eq!(
        *shown.borrow(),
        [2, 14, 16],
        "the body goes on to follow it"
    );
}

#[test]
fn a_state_derived_from_a_derived_one_follows_a_handler() {
    let _composition = composition();
    let source = mutableStateOf(1u32);
    let doubled = derivedStateOf(move || source.get() * 2);
    let big = derivedStateOf(move || doubled.get() >= 10);
    let read = handle(|| {
        source.set(5);
        let first = big.get();
        source.set(4);
        (first, big.get())
    });
    assert_eq!(read, (true, false));
}

#[test]
fn reads_without_a_write_between_them_derive_once() {
    let _composition = composition();
    let source = mutableStateOf(1u32);
    let runs = Rc::new(Cell::new(0u32));
    let counted = Rc::clone(&runs);
    let doubled = derivedStateOf(move || {
        counted.set(counted.get() + 1);
        source.get() * 2
    });
    handle(|| {
        doubled.get();
        assert_eq!(runs.get(), 1, "nothing was written");
        source.set(5);
        for _ in 0..8 {
            assert_eq!(doubled.get(), 10);
        }
        assert_eq!(runs.get(), 2);
    });
}

#[test]
fn a_nested_handler_sees_the_writes_around_it_and_hands_its_own_over() {
    let _composition = composition();
    let (left, right) = (mutableStateOf(1u32), mutableStateOf(10u32));
    let sum = derivedStateOf(move || left.get() + right.get());
    handle(|| {
        left.set(2);
        handle(|| {
            assert_eq!(sum.get(), 12);
            right.set(20);
            assert_eq!(sum.get(), 22);
        });
        assert_eq!(sum.get(), 22);
        handle(|| right.set(30));
        assert_eq!(sum.get(), 32, "a nested write that no one read through yet");
    });
    assert_eq!(sum.get(), 32);
}

#[test]
fn a_read_after_a_nested_snapshot_applies_sees_the_writes_of_both() {
    let _composition = composition();
    let (left, right) = (mutableStateOf(1u32), mutableStateOf(10u32));
    let sum = derivedStateOf(move || left.get() + right.get());
    handle(|| {
        let nested = take_mutable_snapshot(None, None);
        left.set(2);
        nested.enter(|| {
            right.set(20);
            assert_eq!(sum.get(), 21, "it was taken before the write around it");
        });
        nested.apply();
        assert_eq!(sum.get(), 22);
    });
}

#[test]
fn a_failed_handler_leaves_the_derived_state_as_it_was() {
    let _composition = composition();
    let (first, left, right) = (
        mutableStateOf(true),
        mutableStateOf(1u32),
        mutableStateOf(10u32),
    );
    let chosen = derivedStateOf(move || if first.get() { left.get() } else { right.get() });
    fail(|| {
        first.set(false);
        assert_eq!(chosen.get(), 10);
    });
    assert_eq!(chosen.get(), 1);
    left.set(2);
    assert_eq!(chosen.get(), 2, "it still follows what the value came from");
}

#[test]
fn a_failed_handler_keeps_a_change_from_before_it() {
    let _composition = composition();
    let source = mutableStateOf(1u32);
    let doubled = derivedStateOf(move || source.get() * 2);
    source.set(3);
    fail(|| assert_eq!(doubled.get(), 6));
    assert_eq!(doubled.get(), 6);
}

#[test]
fn a_pass_inside_a_handler_sees_the_writes_around_it() {
    let _composition = composition();
    let source = mutableStateOf(1u32);
    let doubled = derivedStateOf(move || source.get() * 2);
    let observer = SnapshotStateObserver::new(|change| change());
    handle(|| {
        source.set(5);
        let read = observer.observe_reads((), |()| {}, || doubled.get());
        assert_eq!(read, 10);
    });
}

#[test]
fn a_pass_after_one_that_wrote_derives_nothing_anew() {
    let _composition = composition();
    let (source, other) = (mutableStateOf(1u32), mutableStateOf(1u32));
    let runs = Rc::new(Cell::new(0u32));
    let counted = Rc::clone(&runs);
    let doubled = derivedStateOf(move || {
        counted.set(counted.get() + 1);
        source.get() * 2
    });
    let observer = SnapshotStateObserver::new(|change| change());
    observer.observe_reads((), |()| {}, || other.set(2));
    observer.observe_reads((), |()| {}, || doubled.get());
    assert_eq!(runs.get(), 1);
}

#[test]
fn a_body_that_writes_sees_what_its_write_derives() {
    let mut composition = composition();
    let source = mutableStateOf(1u32);
    let doubled = derivedStateOf(move || source.get() * 2);
    let seen: Rc<Cell<u32>> = Rc::default();
    let body_saw = Rc::clone(&seen);
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            source.set(4);
            body_saw.set(doubled.get());
        })
        .expect("render succeeds");
    assert_eq!(seen.get(), 8);
}
