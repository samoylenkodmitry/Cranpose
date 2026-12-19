use std::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicUsize, Ordering},
};

use cranpose_core::NodeId;

use crate::noted_ids::NotedIds;

// The notes a log takes between two reads before it stops. Past them the
// next read walks the whole tree, which costs less than a note for every
// change of a screen that animates many nodes in every frame.
const MAX_NOTES: u32 = 4096;

/// How many logs are armed on any thread. Most layout changes happen with
/// none, and this answers that with one load where a thread-local read
/// costs a key lookup on targets without native thread-locals.
static ARMED_LOGS: AtomicUsize = AtomicUsize::new(0);

pub(crate) struct SemanticsLayoutLog {
    armed: Cell<bool>,
    notes: Cell<u32>,
    epoch: Cell<u64>,
    sync: Cell<u64>,
    pending: RefCell<Pending>,
}

// The nodes layout changed since the last sync, and the ids the sync noted.
#[derive(Default)]
struct Pending {
    nodes: Vec<NodeId>,
    noted: NotedIds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayoutSync {
    pub(crate) epoch: u64,
    pub(crate) continuous: bool,
}

impl Default for SemanticsLayoutLog {
    fn default() -> Self {
        Self {
            armed: Cell::new(false),
            notes: Cell::new(0),
            epoch: Cell::new(0),
            sync: Cell::new(1),
            pending: RefCell::default(),
        }
    }
}

impl SemanticsLayoutLog {
    fn set_armed(&self, armed: bool) {
        if self.armed.replace(armed) == armed {
            return;
        }
        if armed {
            ARMED_LOGS.fetch_add(1, Ordering::Relaxed);
        } else {
            ARMED_LOGS.fetch_sub(1, Ordering::Relaxed);
        }
    }

    // Notes that layout changed `node`, while a reader tracks the changes.
    // Out of line: a layout pass calls it only when `any_armed` says a log
    // is armed somewhere.
    #[inline(never)]
    pub(crate) fn record(&self, node: NodeId) {
        if !self.armed.get() {
            return;
        }
        let notes = self.notes.get() + 1;
        if notes > MAX_NOTES {
            self.pending.borrow_mut().nodes.clear();
            self.epoch.set(self.epoch.get().wrapping_add(1));
            self.set_armed(false);
            return;
        }
        self.notes.set(notes);
        let mut pending = self.pending.borrow_mut();
        let Pending { nodes, noted } = &mut *pending;
        if noted.note(node, self.sync.get()) {
            nodes.push(node);
        }
    }

    pub(crate) fn begin_sync(&self, changed: &mut Vec<NodeId>) -> LayoutSync {
        let continuous = self.armed.get();
        changed.clear();
        std::mem::swap(&mut self.pending.borrow_mut().nodes, changed);
        self.sync.set(self.sync.get().wrapping_add(1));
        self.notes.set(0);
        self.set_armed(true);
        LayoutSync {
            epoch: self.epoch.get(),
            continuous,
        }
    }

    // Gives back the room a burst of changed nodes took.
    pub(crate) fn trim(&self) {
        self.pending.borrow_mut().noted.trim(self.sync.get());
    }
}

impl Drop for SemanticsLayoutLog {
    fn drop(&mut self) {
        self.set_armed(false);
    }
}

/// Notes that layout changed `node`, for the semantics logs that are armed,
/// where no app context is at hand: a layout pass records through its own.
#[inline]
pub(crate) fn record_layout_change(node: NodeId) {
    if any_armed() {
        record_armed_layout_change(node);
    }
}

// Whether a log is armed on any thread, read before a layout pass reaches
// for the log of its own app context.
#[inline]
pub(crate) fn any_armed() -> bool {
    ARMED_LOGS.load(Ordering::Relaxed) != 0
}

#[inline(never)]
fn record_armed_layout_change(node: NodeId) {
    crate::render_state::with_current_semantics_layout_log(|log| log.record(node));
}

#[cfg(test)]
#[path = "tests/semantics_layout_log_tests.rs"]
mod tests;
