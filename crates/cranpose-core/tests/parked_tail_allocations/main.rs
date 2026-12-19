// A group that enters before a run of groups parks that run aside while its
// body remembers values, in a buffer the next entering group takes again. A
// run longer than a small buffer holds costs the entering group no more
// allocations than a short run.

use std::{alloc::System, cell::Cell, rc::Rc};

use cranpose_core::{Composition, MemoryApplier, MutableState, location_key, remember, with_key};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[macro_use]
#[path = "../../../coroflow/tests/support/main_thread_test.rs"]
mod main_thread_test;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

// Runs shorter and longer than the 1,024 records a small parked buffer holds.
const SHORT_TAIL: usize = 500;
const LONG_TAIL: usize = 1500;
// Enough remembered values for the entering group to park the run after it.
const ENTERING_ITEMS: usize = 24;
const WARM_UP_FLIPS: usize = 8;
const MEASURED_FLIPS: usize = 16;

// One group with one remembered value: each value that enters counts toward
// parking.
#[cranpose_macros::composable]
fn Item() {
    let _ = remember(|| ());
}

// An entering group of `ENTERING_ITEMS` items, while `entering` holds, before
// `tail` items.
#[cranpose_macros::composable]
fn Root(entering: MutableState<bool>, tail: usize, entered: Rc<Cell<usize>>) {
    if entering.value() {
        entered.set(entered.get() + 1);
        with_key(&"entering", || {
            for index in 0..ENTERING_ITEMS {
                with_key(&index, || Item());
            }
        });
    }
    // In a group of their own, the tail items stay out of the root's
    // children, which the entering group's key is matched against.
    with_key(&"tail", || {
        for index in 0..tail {
            with_key(&index, || Item());
        }
    });
}

// The allocations and reallocations of `MEASURED_FLIPS` entries and leaves of
// the entering group before `tail` items, after a warm-up.
fn flip_allocations(tail: usize) -> (usize, usize) {
    let mut composition = Composition::new(MemoryApplier::new());
    let entering = MutableState::with_runtime(false, composition.runtime_handle());
    let root_key = location_key(file!(), line!(), column!());
    let entered = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&entered);
    composition
        .render(root_key, move || Root(entering, tail, Rc::clone(&counter)))
        .expect("initial render");
    let mut flip = |composition: &mut Composition<MemoryApplier>, value: bool| {
        entering.set(value);
        let region = Region::new(GLOBAL);
        composition
            .process_invalid_scopes()
            .expect("entering group flip");
        let change = region.change();
        (change.allocations, change.reallocations)
    };
    for _ in 0..WARM_UP_FLIPS {
        flip(&mut composition, true);
        flip(&mut composition, false);
    }
    let (mut allocations, mut reallocations) = (0, 0);
    for _ in 0..MEASURED_FLIPS {
        for value in [true, false] {
            let (flip_allocations, flip_reallocations) = flip(&mut composition, value);
            allocations += flip_allocations;
            reallocations += flip_reallocations;
        }
    }
    assert_eq!(
        entered.get(),
        WARM_UP_FLIPS + MEASURED_FLIPS,
        "the entering group entered on each flip"
    );
    (allocations, reallocations)
}

fn a_long_parked_run_allocates_as_a_short_one() {
    assert_eq!(
        flip_allocations(LONG_TAIL),
        flip_allocations(SHORT_TAIL),
        "an entering group before {LONG_TAIL} items allocated more than before {SHORT_TAIL}"
    );
}

main_thread_test!(a_long_parked_run_allocates_as_a_short_one);
