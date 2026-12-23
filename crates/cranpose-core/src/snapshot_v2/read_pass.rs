use std::{cell::RefCell, rc::Rc};

use smallvec::SmallVec;

use super::{
    AnySnapshot, ReadObserver, TransparentObserverMutableSnapshot, current_snapshot,
    current_snapshot_reads_into, enter_snapshot_scope, notify_apply_observers,
    take_transparent_observer_mutable_snapshot_reusing,
};
use crate::state::StateObject;

// Keeps the snapshot of a pass when the pass ends, and also when it panics:
// the states keep what it wrote, so their observers have to hear it.
struct EndedPass<'a> {
    passes: &'a ReadPasses,
    snapshot: Rc<TransparentObserverMutableSnapshot>,
}

impl Drop for EndedPass<'_> {
    fn drop(&mut self) {
        self.snapshot.dispose();
        self.passes.last.replace(Some(Rc::clone(&self.snapshot)));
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
    pub(crate) fn run<R>(&self, observer: &ReadObserver, pass: impl FnOnce() -> R) -> R {
        if current_snapshot_reads_into(observer) {
            return pass();
        }
        // The last pass panicked if its writes still wait.
        self.tell_writes();
        let snapshot = take_transparent_observer_mutable_snapshot_reusing(
            Some(Rc::clone(observer)),
            None,
            self.last.take(),
        );
        let ended = EndedPass {
            passes: self,
            snapshot,
        };
        // The observer reads nothing yet, so this snapshot is not the current one.
        enter_snapshot_scope(
            AnySnapshot::TransparentMutable(Rc::clone(&ended.snapshot)),
            pass,
        )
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
