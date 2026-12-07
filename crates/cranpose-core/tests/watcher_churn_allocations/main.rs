// Allocation and invalidation checks for conditional state reads across an
// indexed watcher list. Flipping one reader on and off past warm-up must keep
// unsubscribed readers out of recomposition without allocating a new index.

use std::{alloc::System, cell::Cell, rc::Rc};

use cranpose_core::{Composition, MemoryApplier, MutableState, location_key, with_key};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[macro_use]
#[path = "../../../coroflow/tests/support/main_thread_test.rs"]
mod main_thread_test;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const WARM_UP_FLIPS: usize = 64;
const MEASURED_FLIPS: usize = 80;

#[cranpose_macros::composable]
fn SteadyReader(shared: MutableState<u32>, count: Rc<Cell<usize>>) {
    let _: u32 = shared.value();
    count.set(count.get() + 1);
}

#[cranpose_macros::composable]
fn ConditionalReader(flag: MutableState<bool>, shared: MutableState<u32>, count: Rc<Cell<usize>>) {
    if flag.value() {
        let _: u32 = shared.value();
    }
    count.set(count.get() + 1);
}

fn check_conditional_read_churn(label: &str, steady_readers: usize) {
    let mut composition = Composition::new(MemoryApplier::new());
    let runtime = composition.runtime_handle();
    let shared = MutableState::with_runtime(0u32, runtime.clone());
    let flag = MutableState::with_runtime(true, runtime);
    let steady_count = Rc::new(Cell::new(0usize));
    let cond_count = Rc::new(Cell::new(0usize));
    let root_key = location_key(file!(), line!(), column!());

    {
        let steady_count = Rc::clone(&steady_count);
        let cond_count = Rc::clone(&cond_count);
        composition
            .render(root_key, || {
                for index in 0..steady_readers {
                    with_key(&index, || {
                        SteadyReader(shared, Rc::clone(&steady_count));
                    });
                }
                with_key(&steady_readers, || {
                    ConditionalReader(flag, shared, Rc::clone(&cond_count));
                });
            })
            .expect("initial render");
    }

    let mut next_value = 1u32;
    let mut assert_write = |composition: &mut Composition<MemoryApplier>, expect_cond: usize| {
        steady_count.set(0);
        cond_count.set(0);
        shared.set(next_value);
        next_value += 1;
        composition
            .process_invalid_scopes()
            .expect("process shared write");
        assert_eq!(
            steady_count.get(),
            steady_readers,
            "{label}: expected all steady readers to recompose"
        );
        assert_eq!(
            cond_count.get(),
            expect_cond,
            "{label}: unexpected conditional reader recomposition count"
        );
    };

    // Subscribed while the flag is true.
    assert_write(&mut composition, 1);

    // Unsubscribed once the flag flips to false.
    cond_count.set(0);
    flag.set(false);
    composition
        .process_invalid_scopes()
        .expect("process flag false");
    assert_eq!(cond_count.get(), 1, "{label}: flag false");
    assert_write(&mut composition, 0);

    // Re-subscribed once the flag returns to true.
    cond_count.set(0);
    flag.set(true);
    composition
        .process_invalid_scopes()
        .expect("process flag true");
    assert_eq!(cond_count.get(), 1, "{label}: flag true");
    assert_write(&mut composition, 1);

    // Warm up through repeated compactions before measuring allocations.
    for _ in 0..WARM_UP_FLIPS {
        flag.set(false);
        composition
            .process_invalid_scopes()
            .expect("warm-up flag false");
        flag.set(true);
        composition
            .process_invalid_scopes()
            .expect("warm-up flag true");
    }

    // Measure `process_invalid_scopes`, where the conditional reader drops and
    // re-registers its subscription to `shared` without counting `flag.set`'s
    // constant snapshot-write overhead.
    let mut allocations = 0usize;
    let mut reallocations = 0usize;
    let mut bytes_allocated = 0usize;
    for _ in 0..MEASURED_FLIPS {
        for next_flag in [false, true] {
            flag.set(next_flag);
            let region = Region::new(GLOBAL);
            composition
                .process_invalid_scopes()
                .expect("measured flag flip");
            let change = region.change();
            allocations += change.allocations;
            reallocations += change.reallocations;
            bytes_allocated += change.bytes_allocated;
        }
    }
    assert_eq!(
        (allocations, reallocations, bytes_allocated),
        (0, 0, 0),
        "{label}: expected 0 recomposition allocations across {MEASURED_FLIPS} flips"
    );

    // Dropped reader still stays unsubscribed after steady-state churn.
    flag.set(false);
    composition
        .process_invalid_scopes()
        .expect("post-churn flag false");
    assert_write(&mut composition, 0);
}

fn conditional_read_churn_does_not_allocate_or_recompose_dropped_reader() {
    // 16 <-> 17 crosses the index activation threshold.
    check_conditional_read_churn("threshold 16<->17", 16);
    // 31 <-> 32 compacts a full 32-slot vector on every flip.
    check_conditional_read_churn("full-cap 31<->32", 31);
    // 32 <-> 33 crosses the 64 <-> 128 index bucket power-of-two boundary.
    check_conditional_read_churn("bucket-boundary 32<->33", 32);
}

main_thread_test!(conditional_read_churn_does_not_allocate_or_recompose_dropped_reader);
