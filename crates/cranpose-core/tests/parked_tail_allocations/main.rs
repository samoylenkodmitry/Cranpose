// A group that enters before a run of groups parks that run aside while its
// body remembers values, in a buffer the next entering group takes again. A
// buffer that grew for a run longer than a small buffer holds waits only
// while runs park runs that long, earlier in the frame or in the frame
// before: long runs in one frame share a buffer, a long run parked each
// frame allocates no more than a short one, a long run parked once lets its
// buffer go in its own frame, and the buffer of the last frame of a streak
// goes at the end of the first frame that parks no long run.

use std::{alloc::System, cell::Cell, rc::Rc};

use cranpose_core::{Composition, MemoryApplier, MutableState, location_key, remember, with_key};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, Stats, StatsAlloc};

#[macro_use]
#[path = "../../../coroflow/tests/support/main_thread_test.rs"]
mod main_thread_test;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

// The items after the short entering group and after the long one: two
// groups an item make runs shorter and longer than the 1,024 records a small
// parked buffer holds.
const SHORT_TAIL: usize = 200;
const LONG_TAIL: usize = 1500;
// Enough remembered values for an entering group to park the run after it.
const ENTERING_ITEMS: usize = 24;
// The entering groups before all the items.
const LONG_RUNS: usize = 3;
// Far less than the buffer of a long run: the bytes by which the frames of
// two scenes may differ as their tables and maps grow apart.
const NOISE_BYTES: isize = 4096;
// The items of five remembered values each after the wide entering group:
// with the short entering group and its items after them, a run of fewer
// groups than a small buffer holds and more values.
const WIDE_ITEMS: usize = 200;

// One group with one remembered value: each value that enters counts toward
// parking.
#[cranpose_macros::composable]
fn Item() {
    remember(|| ());
}

// One group with five remembered values.
#[cranpose_macros::composable]
fn WideItem() {
    remember(|| 0u8);
    remember(|| 1u8);
    remember(|| 2u8);
    remember(|| 3u8);
    remember(|| 4u8);
}

#[cranpose_macros::composable]
fn WideItems() {
    for index in 0..WIDE_ITEMS {
        with_key(&index, || WideItem());
    }
}

#[cranpose_macros::composable]
fn Items(count: usize) {
    for index in 0..count {
        with_key(&index, || Item());
    }
}

// A group under `key`: under a new key, a group that enters and counts its
// entry.
#[cranpose_macros::composable]
fn Entering(key: usize, entered: Rc<Cell<usize>>) {
    with_key(&key, || {
        remember(|| entered.set(entered.get() + 1));
        Items(ENTERING_ITEMS);
    });
}

// The entering groups: `LONG_RUNS` before all the items, one before the
// wide items and one before the last `SHORT_TAIL` items. In groups of their
// own, the items stay out of the root's children, which the entering groups'
// keys are matched against.
#[cranpose_macros::composable]
fn MovedSeparator(index: usize, flip: bool, births: Rc<Cell<usize>>) {
    let order = if flip { [1usize, 0] } else { [0usize, 1] };
    for item in order {
        with_key(&("sep", index, item), || {
            let born = remember(|| {
                let next = births.get() + 1;
                births.set(next);
                (index, item, next)
            });
            born.with(|&(saved_index, saved_item, _)| {
                assert_eq!(
                    (saved_index, saved_item),
                    (index, item),
                    "moved separator must keep its remembered identity",
                );
            });
        });
    }
}

#[cranpose_macros::composable]
fn Root(
    long_keys: [MutableState<usize>; LONG_RUNS],
    wide_key: MutableState<usize>,
    short_key: MutableState<usize>,
    entered: Rc<Cell<usize>>,
    sep_births: Rc<Cell<usize>>,
) {
    for (index, key) in long_keys.into_iter().enumerate() {
        let generation = key.value();
        with_key(&index, || Entering(generation, Rc::clone(&entered)));
        if index + 1 < LONG_RUNS {
            // Flipping the next pair forces a later-sibling move between
            // entering groups so each wide insertion parks distinctly.
            let flip = long_keys[index + 1].value() % 2 == 1;
            with_key(&("barrier", index), || {
                MovedSeparator(index, flip, Rc::clone(&sep_births));
            });
        }
    }
    with_key(&"items", || Items(LONG_TAIL - SHORT_TAIL));
    with_key(&"wide", || {
        Entering(wide_key.value(), Rc::clone(&entered));
    });
    with_key(&"wide items", || WideItems());
    with_key(&"short", || {
        Entering(short_key.value(), Rc::clone(&entered));
    });
    with_key(&"tail", || Items(SHORT_TAIL));
}

#[derive(Clone, Copy)]
enum Run {
    Short,
    Long,
    // Fewer groups than a small buffer holds and more remembered values.
    Wide,
}

// The allocator calls of a frame's composition and of its end.
struct Frame {
    composition: Stats,
    end: Stats,
}

struct Scene {
    composition: Composition<MemoryApplier>,
    long_keys: [MutableState<usize>; LONG_RUNS],
    wide_key: MutableState<usize>,
    short_key: MutableState<usize>,
    entered: Rc<Cell<usize>>,
    sep_births: Rc<Cell<usize>>,
}

impl Scene {
    // A composition of `Root`, a frame of long runs that takes the small
    // spare buffers an earlier composition on the thread left, then two
    // frames that park nothing, which let go of the long one.
    fn new() -> Self {
        let mut composition = Composition::new(MemoryApplier::new());
        let runtime = composition.runtime_handle();
        let long_keys =
            std::array::from_fn(|_| MutableState::with_runtime(0usize, runtime.clone()));
        let wide_key = MutableState::with_runtime(0usize, runtime.clone());
        let short_key = MutableState::with_runtime(0usize, runtime);
        let entered = Rc::new(Cell::new(0usize));
        let sep_births = Rc::new(Cell::new(0usize));
        let counter = Rc::clone(&entered);
        let births_counter = Rc::clone(&sep_births);
        let root_key = location_key(file!(), line!(), column!());
        composition
            .render(root_key, move || {
                Root(
                    long_keys,
                    wide_key,
                    short_key,
                    Rc::clone(&counter),
                    Rc::clone(&births_counter),
                );
            })
            .expect("initial render");
        assert_eq!(
            sep_births.get(),
            2 * (LONG_RUNS - 1),
            "initial render must create every moved separator once",
        );
        let mut scene = Self {
            composition,
            long_keys,
            wide_key,
            short_key,
            entered,
            sep_births,
        };
        scene.park_long(LONG_RUNS);
        scene.idle();
        scene.idle();
        scene
    }

    // A frame in which a group enters before a run of the given length.
    fn park(&mut self, run: Run) -> Frame {
        match run {
            Run::Short => self.enter(&[self.short_key]),
            Run::Wide => self.enter(&[self.wide_key]),
            Run::Long => self.park_long(1),
        }
    }

    // A frame in which `runs` groups enter before long runs.
    fn park_long(&mut self, runs: usize) -> Frame {
        let keys = self.long_keys;
        self.enter(&keys[..runs])
    }

    // A frame in which a group enters under each of `keys`.
    fn enter(&mut self, keys: &[MutableState<usize>]) -> Frame {
        for key in keys {
            key.set(key.value() + 1);
        }
        let entered = self.entered.get();
        let region = Region::new(GLOBAL);
        self.composition
            .process_invalid_scopes()
            .expect("entering groups enter");
        let composition = region.change();
        assert_eq!(
            self.entered.get(),
            entered + keys.len(),
            "each group entered"
        );
        assert_eq!(
            self.sep_births.get(),
            2 * (LONG_RUNS - 1),
            "moved separator keys must keep their remembered values"
        );
        Frame {
            composition,
            end: self.idle(),
        }
    }

    // A frame that changes nothing: the allocator calls of its end.
    fn idle(&mut self) -> Stats {
        let region = Region::new(GLOBAL);
        self.composition.applier_mut().end_recycle_frame();
        region.change()
    }
}

// The bytes that the fourth consecutive frame that parks a `run` allocates
// or grows.
fn streak_bytes(run: Run) -> isize {
    let mut scene = Scene::new();
    for _ in 0..3 {
        scene.park(run);
    }
    let frame = scene.park(run);
    grown_bytes(&frame.composition) + grown_bytes(&frame.end)
}

fn a_long_run_parked_each_frame_allocates_as_a_short_one() {
    let short = streak_bytes(Run::Short);
    for run in [Run::Long, Run::Wide] {
        let bytes = streak_bytes(run);
        assert!(
            bytes < short + NOISE_BYTES,
            "a group entering before a long run each frame allocated {bytes} bytes, \
             before {SHORT_TAIL} items {short}"
        );
    }
}

// The blocks that the next two frame ends free after a frame that parks a
// long run, which follows a streak of long runs and a frame that parked none.
fn after_gap_frame_end_frees() -> usize {
    let mut scene = Scene::new();
    scene.park(Run::Long);
    scene.park(Run::Long);
    scene.idle();
    let frame = scene.park(Run::Long);
    frame.end.deallocations + scene.idle().deallocations
}

fn a_long_run_after_a_gap_lets_its_buffer_go_in_its_frame() {
    assert_eq!(
        after_gap_frame_end_frees(),
        0,
        "a frame end let go of the buffer of a long run that followed a frame with none"
    );
}

// The blocks the end of a frame that parks a short run frees, after three
// frames that parked long runs.
fn streak_end_frees() -> usize {
    let mut scene = Scene::new();
    for _ in 0..3 {
        scene.park(Run::Long);
    }
    scene.park(Run::Short).end.deallocations
}

fn a_streaks_buffer_leaves_at_the_end_of_a_frame_with_no_long_run() {
    assert!(
        streak_end_frees() > 0,
        "the end of a frame that parked no long run after a streak kept the streak's buffer"
    );
}

// The bytes that a frame that parks `runs` long runs allocates or grows,
// after frames that parked none.
fn long_runs_bytes(runs: usize) -> isize {
    grown_bytes(&Scene::new().park_long(runs).composition)
}

fn grown_bytes(change: &Stats) -> isize {
    change.bytes_allocated as isize + change.bytes_reallocated.max(0)
}

fn long_runs_in_one_frame_share_a_buffer() {
    let one = long_runs_bytes(1);
    let two = long_runs_bytes(2);
    let three = long_runs_bytes(3);
    assert!(
        2 * (three - two) < two - one,
        "a third long run in a frame allocated {} bytes, the second {}",
        three - two,
        two - one
    );
}

fn parked_tail_buffers() {
    long_runs_in_one_frame_share_a_buffer();
    a_long_run_parked_each_frame_allocates_as_a_short_one();
    a_long_run_after_a_gap_lets_its_buffer_go_in_its_frame();
    a_streaks_buffer_leaves_at_the_end_of_a_frame_with_no_long_run();
}

main_thread_test!(parked_tail_buffers);
