// One thousand scopes each reading a distinct state updated in one snapshot
// apply, gating SnapshotStateObserver::handle_apply at O(N).

use std::{cell::Cell, rc::Rc};

use cranpose_core::{
    DefaultScheduler, OwnedMutableState, Runtime, SnapshotStateObserver, scheduler_ref, snapshot_v2,
};

const STATES: usize = 1_000;

pub(crate) struct ObserverManyStates {
    runtime: Runtime,
    observer: SnapshotStateObserver,
    states: Vec<OwnedMutableState<usize>>,
    hits: Rc<Cell<usize>>,
    next: Cell<usize>,
}

impl ObserverManyStates {
    pub(crate) fn new() -> Self {
        let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
        let states: Vec<_> = (0..STATES)
            .map(|_| OwnedMutableState::with_runtime(0_usize, runtime.handle()))
            .collect();
        let observer = SnapshotStateObserver::new(|task| task());
        observer.start();
        let hits = Rc::new(Cell::new(0_usize));
        for (scope, state) in states.iter().enumerate() {
            let sink = Rc::clone(&hits);
            observer.observe_reads(
                scope,
                move |_| sink.set(sink.get() + 1),
                || {
                    let _: usize = state.get();
                },
            );
        }
        Self {
            runtime,
            observer,
            states,
            hits,
            next: Cell::new(0),
        }
    }

    pub(crate) fn step(&self) {
        let value = self.next.get() + 1;
        self.next.set(value);
        self.hits.set(0);
        let snapshot = snapshot_v2::take_mutable_snapshot(None, None);
        snapshot.enter(|| {
            for state in &self.states {
                state.set(value);
            }
        });
        snapshot.apply().check();
        // Drain queued state-invalidation UI tasks and advance the global
        // snapshot as a frame pass does so neither UI tasks nor unused state
        // records accumulate across frames.
        self.runtime.handle().drain_ui();
        snapshot_v2::advance_global_snapshot(snapshot_v2::allocate_record_id());
        assert_eq!(
            self.hits.get(),
            STATES,
            "1,000-state apply notifies all 1,000 scopes once",
        );
    }
}

impl Drop for ObserverManyStates {
    fn drop(&mut self) {
        self.observer.clear_all();
        self.observer.stop();
    }
}
