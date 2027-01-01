use std::{cell::Cell, rc::Rc};

use cranpose_core::{Composition, MemoryApplier, MutableState, location_key};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadPlan {
    SingleA,
    SingleB,
    MultiBC,
    SingleC,
    Stateless,
    BackwardWriteA,
}

#[cranpose_macros::composable]
fn fast_slot_reader(
    plan: ReadPlan,
    state_a: MutableState<u32>,
    state_b: MutableState<u32>,
    state_c: MutableState<u32>,
    runs: Rc<Cell<usize>>,
    seen: Rc<Cell<u32>>,
) {
    runs.set(runs.get() + 1);
    match plan {
        ReadPlan::SingleA => {
            let first = state_a.value();
            let second = state_a.value();
            seen.set(first + second);
        }
        ReadPlan::SingleB => seen.set(state_b.value()),
        ReadPlan::MultiBC => seen.set(state_b.value() + state_c.value()),
        ReadPlan::SingleC => seen.set(state_c.value()),
        ReadPlan::Stateless => seen.set(0),
        ReadPlan::BackwardWriteA => {
            let current = state_a.value();
            seen.set(current);
            if current == 10 {
                state_a.set_value(11);
            }
        }
    }
}

#[cranpose_macros::composable]
fn fast_slot_host(
    plan: MutableState<ReadPlan>,
    state_a: MutableState<u32>,
    state_b: MutableState<u32>,
    state_c: MutableState<u32>,
    runs: Rc<Cell<usize>>,
    seen: Rc<Cell<u32>>,
) {
    fast_slot_reader(plan.value(), state_a, state_b, state_c, runs, seen);
}

struct FastSlotHarness {
    composition: Composition<MemoryApplier>,
    plan: MutableState<ReadPlan>,
    state_a: MutableState<u32>,
    state_b: MutableState<u32>,
    state_c: MutableState<u32>,
    runs: Rc<Cell<usize>>,
    seen: Rc<Cell<u32>>,
}

impl FastSlotHarness {
    fn new(initial: ReadPlan, abc: [u32; 3]) -> Self {
        let mut composition = Composition::new(MemoryApplier::new());
        let runtime = composition.runtime_handle();
        let plan = MutableState::with_runtime(initial, runtime.clone());
        let state_a = MutableState::with_runtime(abc[0], runtime.clone());
        let state_b = MutableState::with_runtime(abc[1], runtime.clone());
        let state_c = MutableState::with_runtime(abc[2], runtime);
        let runs = Rc::new(Cell::new(0_usize));
        let seen = Rc::new(Cell::new(99_u32));
        let key = location_key(file!(), line!(), column!());
        let mut content = {
            let (runs, seen) = (Rc::clone(&runs), Rc::clone(&seen));
            move || {
                fast_slot_host(
                    plan,
                    state_a,
                    state_b,
                    state_c,
                    Rc::clone(&runs),
                    Rc::clone(&seen),
                );
            }
        };
        composition.render(key, &mut content).expect("first render");
        Self {
            composition,
            plan,
            state_a,
            state_b,
            state_c,
            runs,
            seen,
        }
    }

    fn settle(&mut self, msg: &str) {
        while self.composition.process_invalid_scopes().expect(msg) {}
    }
}

#[test]
fn recompose_scope_fast_slot_handles_transitions_and_backward_writes() {
    let mut h = FastSlotHarness::new(ReadPlan::SingleA, [1, 2, 3]);
    assert_eq!(
        (h.runs.get(), h.seen.get()),
        (1, 2),
        "initial repeated 1-state read",
    );
    assert!(
        h.state_a.as_state().has_subscribers() && !h.state_b.as_state().has_subscribers(),
        "only state_a subscribed initially",
    );

    h.state_a.set_value(5);
    h.settle("recompose a");
    assert_eq!(
        (h.runs.get(), h.seen.get()),
        (2, 10),
        "1-state fast-slot recomposition tracks repeated read",
    );

    h.plan.set_value(ReadPlan::SingleB);
    h.settle("switch to b");
    assert!(
        !h.state_a.as_state().has_subscribers() && h.state_b.as_state().has_subscribers(),
        "switching 1-state -> other 1-state unsubscribes state_a",
    );
    h.state_a.set_value(99);
    assert!(
        !h.composition.process_invalid_scopes().expect("a ignored"),
        "mutating old fast_state does not invalidate scope",
    );

    h.plan.set_value(ReadPlan::MultiBC);
    h.settle("switch to multi");
    assert!(
        h.state_b.as_state().has_subscribers() && h.state_c.as_state().has_subscribers(),
        "multi-state subscribes both state_b and state_c",
    );
    h.state_c.set_value(7);
    h.settle("recompose c");
    assert_eq!(h.seen.get(), 9, "multi-state reads updated c");

    h.plan.set_value(ReadPlan::SingleC);
    h.settle("back to single c");
    assert!(
        !h.state_b.as_state().has_subscribers() && h.state_c.as_state().has_subscribers(),
        "shrinking back to 1-state restores fast_state to state_c",
    );

    h.plan.set_value(ReadPlan::Stateless);
    h.settle("become stateless");
    assert!(
        !h.state_c.as_state().has_subscribers(),
        "stateless body drops fast_state subscription",
    );

    h.state_a.set_value(10);
    h.plan.set_value(ReadPlan::BackwardWriteA);
    h.settle("backward write");
    assert_eq!(
        h.seen.get(),
        11,
        "running write to fast_state schedules follow-up recompose",
    );
}

#[test]
fn recompose_scope_stateless_transition_clears_and_restores_subscriptions() {
    let mut h = FastSlotHarness::new(ReadPlan::Stateless, [10, 20, 30]);
    assert_eq!(
        (h.runs.get(), h.seen.get()),
        (1, 0),
        "initial stateless run",
    );
    assert!(
        !h.state_a.as_state().has_subscribers(),
        "stateless scope subscribes to no state",
    );

    h.plan.set_value(ReadPlan::SingleA);
    h.settle("transition 0 -> 1 read");
    assert_eq!(
        (h.runs.get(), h.seen.get()),
        (2, 20),
        "transition from 0-read to 1-read subscribes and runs",
    );
    assert!(
        h.state_a.as_state().has_subscribers(),
        "HasSubscriptions enabled for 1-read body",
    );

    h.plan.set_value(ReadPlan::Stateless);
    h.settle("transition 1 -> 0 read");
    assert_eq!(
        (h.runs.get(), h.seen.get()),
        (3, 0),
        "1-read -> 0-read clears subscriptions without short-circuiting",
    );
    assert!(
        !h.state_a.as_state().has_subscribers(),
        "0-read body drops prior subscription and clears HasSubscriptions",
    );

    h.state_a.set_value(50);
    assert!(
        !h.composition
            .process_invalid_scopes()
            .expect("0-read ignores a"),
        "stale state_a write does not invalidate scope after 1 -> 0 transition",
    );

    h.plan.set_value(ReadPlan::SingleA);
    h.settle("restore 1 read");
    assert_eq!(
        h.seen.get(),
        100,
        "transitioning 0-read -> 1-read again reads fresh state_a",
    );
    h.state_a.set_value(75);
    h.settle("invalidate restored 1 read");
    assert_eq!(
        h.seen.get(),
        150,
        "restored 1-state subscription invalidates cleanly on mutation",
    );
}
