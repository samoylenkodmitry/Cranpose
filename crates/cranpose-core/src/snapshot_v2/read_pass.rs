use std::{cell::RefCell, rc::Rc};

use smallvec::SmallVec;

use super::{
    AnySnapshot, ReadObserver, SnapshotAround, SnapshotId, TransparentObserverMutableSnapshot,
    current_snapshot, notify_apply_observers, replace_current_snapshot, snapshot_around_pass,
    take_transparent_observer_mutable_snapshot_reusing,
};
use crate::state::StateObject;

// Holds the snapshot around a pass while the snapshot of the pass is the
// current one. Keeps the latter when the pass ends, and also when it panics:
// the states keep what it wrote, so their observers have to hear it.
struct RunningPass<'a> {
    passes: &'a ReadPasses,
    around: Option<AnySnapshot>,
}

impl Drop for RunningPass<'_> {
    fn drop(&mut self) {
        let ended = replace_current_snapshot(self.around.take());
        if let Some(AnySnapshot::TransparentMutable(snapshot)) = ended {
            snapshot.close();
            self.passes.last.replace(Some(snapshot));
        }
    }
}

/// The passes of one read observer.
#[derive(Default)]
pub(crate) struct ReadPasses {
    // The snapshot of the last pass, for the next one to enter again.
    last: RefCell<Option<Rc<TransparentObserverMutableSnapshot>>>,
}

impl ReadPasses {
    /// Runs `pass` and tells its reads to `observer`. Its writes wait for
    /// [`Self::tell_writes`], or for the next pass when this one panics.
    #[inline]
    pub(crate) fn run<R>(&self, observer: &ReadObserver, pass: impl FnOnce() -> R) -> R {
        let _running = self.start(observer);
        pass()
    }

    // Makes the snapshot of a pass the current one until the result drops.
    // `None` inside an earlier pass, whose snapshot serves this one too. Out of
    // line: each type of closure has a copy of `run`.
    #[inline(never)]
    fn start(&self, observer: &ReadObserver) -> Option<RunningPass<'_>> {
        // The last pass panicked if its writes still wait. Told here, they can
        // move the global snapshot.
        self.tell_writes();
        let reopened = match snapshot_around_pass(observer) {
            SnapshotAround::ThisPass => return None,
            SnapshotAround::Global(id) => self.reopen_last(id, observer),
            SnapshotAround::Other => None,
        };
        let snapshot = reopened.unwrap_or_else(|| {
            take_transparent_observer_mutable_snapshot_reusing(
                Some(Rc::clone(observer)),
                None,
                self.last.take(),
            )
        });
        let around = replace_current_snapshot(Some(AnySnapshot::TransparentMutable(snapshot)));
        Some(RunningPass {
            passes: self,
            around,
        })
    }

    // The snapshot of the last pass, if it still shows what the global snapshot
    // at `global` does.
    fn reopen_last(
        &self,
        global: SnapshotId,
        observer: &ReadObserver,
    ) -> Option<Rc<TransparentObserverMutableSnapshot>> {
        let mut last = self.last.borrow_mut();
        let ended = last.as_mut().and_then(Rc::get_mut)?;
        if ended.reopen(global, observer) {
            last.take()
        } else {
            None
        }
    }

    /// Tells the observers of the states that the last pass wrote. A snapshot
    /// around the pass takes the writes and tells them once it is applied.
    #[inline]
    pub(crate) fn tell_writes(&self) {
        let wrote = self
            .last
            .borrow()
            .as_ref()
            .is_some_and(|last| last.has_pending_changes());
        if wrote {
            self.hand_over_writes();
        }
    }

    // Out of line: few passes write a state.
    #[cold]
    #[inline(never)]
    fn hand_over_writes(&self) {
        let Some(last) = self.last.take() else {
            return;
        };
        let written: SmallVec<[Rc<dyn StateObject>; 8]> = last
            .state
            .modified
            .borrow_mut()
            .drain()
            .map(|(_, (state, _))| state)
            .collect();
        last.state.see_writes_up_to(None);
        match current_snapshot() {
            None | Some(AnySnapshot::Global(_)) => {
                notify_apply_observers(&written, last.snapshot_id());
            }
            Some(around) => {
                for state in written {
                    around.record_write(state);
                }
            }
        }
        self.last.replace(Some(last));
    }
}
