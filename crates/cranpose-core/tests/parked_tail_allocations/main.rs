// A group that enters before a run of groups parks that run aside while its
// body remembers values, in a buffer the next entering group takes again. A
// run longer than a small buffer holds costs the entering group no more
// allocations than a short run, and its buffer leaves at the end of the
// first frame that parks nothing.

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
    remember(|| ());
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

// A composition of `Root` before `tail` items, with the state that lets the
// entering group in and the count of its entries.
fn composed(
    tail: usize,
) -> (
    Composition<MemoryApplier>,
    MutableState<bool>,
    Rc<Cell<usize>>,
) {
    let mut composition = Composition::new(MemoryApplier::new());
    let entering = MutableState::with_runtime(false, composition.runtime_handle());
    let root_key = location_key(file!(), line!(), column!());
    let entered = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&entered);
    composition
        .render(root_key, move || Root(entering, tail, Rc::clone(&counter)))
        .expect("initial render");
    (composition, entering, entered)
}

// The allocations and reallocations of `MEASURED_FLIPS` entries and leaves of
// the entering group before `tail` items, after a warm-up.
fn flip_allocations(tail: usize) -> (usize, usize) {
    let (mut composition, entering, entered) = composed(tail);
    let flip = |composition: &mut Composition<MemoryApplier>, value: bool| {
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

// The blocks that a frame's end frees after the frame that parked `tail`
// items once has ended.
fn idle_frame_end_frees(tail: usize) -> usize {
    let (mut composition, entering, entered) = composed(tail);
    // Two idle frames let go of a long buffer an earlier composition on the
    // thread left.
    composition.applier_mut().end_recycle_frame();
    composition.applier_mut().end_recycle_frame();
    entering.set(true);
    composition
        .process_invalid_scopes()
        .expect("entering group enters");
    assert_eq!(entered.get(), 1, "the entering group entered");
    composition.applier_mut().end_recycle_frame();
    let region = Region::new(GLOBAL);
    composition.applier_mut().end_recycle_frame();
    region.change().deallocations
}

fn a_long_parked_runs_buffer_leaves_after_an_idle_frame() {
    assert_eq!(
        idle_frame_end_frees(SHORT_TAIL),
        0,
        "an idle frame let a small parked buffer go"
    );
    assert!(
        idle_frame_end_frees(LONG_TAIL) > 0,
        "an idle frame kept the buffer of {LONG_TAIL} parked items"
    );
}

fn parked_tail_buffers() {
    a_long_parked_run_allocates_as_a_short_one();
    a_long_parked_runs_buffer_leaves_after_an_idle_frame();
}

main_thread_test!(parked_tail_buffers);
