use std::rc::{Rc, Weak};

use crate::state::StateObject;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SnapshotWeakSetDebugStats {
    pub len: usize,
    pub capacity: usize,
}

// The written states whose records wait for a cleanup, in the order of their
// writes. A state's record chain holds the mark that keeps it in the set once.
pub(crate) struct SnapshotWeakSet {
    entries: Vec<Weak<dyn StateObject>>,
}

impl std::fmt::Debug for SnapshotWeakSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnapshotWeakSet")
            .field("entry_count", &self.entries.len())
            .finish()
    }
}

impl SnapshotWeakSet {
    pub(crate) const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub(crate) fn add(&mut self, state: &Rc<dyn StateObject>) {
        if state.records().mark_awaiting_cleanup() {
            self.entries.push(Rc::downgrade(state));
        }
    }

    pub(crate) fn remove_if<F>(&mut self, mut predicate: F)
    where
        F: FnMut(&dyn StateObject) -> bool,
    {
        self.entries.retain(|entry| {
            let Some(state) = entry.upgrade() else {
                return false;
            };
            let keep = predicate(&*state);
            if !keep {
                state.records().clear_awaiting_cleanup();
            }
            keep
        });
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn debug_stats(&self) -> SnapshotWeakSetDebugStats {
        SnapshotWeakSetDebugStats {
            len: self.entries.len(),
            capacity: self.entries.capacity(),
        }
    }

    #[cfg(test)]
    pub(crate) fn alive_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.upgrade().is_some())
            .count()
    }
}

impl Default for SnapshotWeakSet {
    fn default() -> Self {
        Self::new()
    }
}

// A state may outlive the set, which goes with its thread's last runtime. The
// next set takes it again.
impl Drop for SnapshotWeakSet {
    fn drop(&mut self) {
        for state in self.entries.iter().filter_map(Weak::upgrade) {
            state.records().clear_awaiting_cleanup();
        }
    }
}

#[cfg(test)]
#[path = "tests/snapshot_weak_set_tests.rs"]
mod tests;
