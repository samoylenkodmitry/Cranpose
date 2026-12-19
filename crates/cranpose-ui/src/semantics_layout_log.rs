use std::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicUsize, Ordering},
};

use cranpose_core::NodeId;

use crate::noted_ids::NotedIds;

const MAX_PENDING: usize = 4096;

/// How many logs are armed on any thread. Most layout changes happen with
/// none, and this answers that with one load where a thread-local read
/// costs a key lookup on targets without native thread-locals.
static ARMED_LOGS: AtomicUsize = AtomicUsize::new(0);

pub(crate) struct SemanticsLayoutLog {
    armed: Cell<bool>,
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
    // One load answers that no log is armed, as `record_layout_change` does.
    #[inline]
    pub(crate) fn record(&self, node: NodeId) {
        if ARMED_LOGS.load(Ordering::Relaxed) != 0 {
            self.record_if_armed(node);
        }
    }

    // Cold and out of line, so a caller's unarmed path pays nothing for
    // the armed one.
    #[cold]
    #[inline(never)]
    fn record_if_armed(&self, node: NodeId) {
        if !self.armed.get() {
            return;
        }
        let mut pending = self.pending.borrow_mut();
        let Pending { nodes, noted } = &mut *pending;
        if !noted.note(node, self.sync.get()) {
            return;
        }
        if nodes.len() < MAX_PENDING {
            nodes.push(node);
            return;
        }
        nodes.clear();
        drop(pending);
        self.epoch.set(self.epoch.get().wrapping_add(1));
        self.set_armed(false);
    }

    pub(crate) fn begin_sync(&self, changed: &mut Vec<NodeId>) -> LayoutSync {
        let continuous = self.armed.get();
        changed.clear();
        std::mem::swap(&mut self.pending.borrow_mut().nodes, changed);
        self.sync.set(self.sync.get().wrapping_add(1));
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

/// Notes that layout changed `node`, for the semantics logs that are armed.
/// The check that none is armed is inlined where a layout state changes.
#[inline]
pub(crate) fn record_layout_change(node: NodeId) {
    if ARMED_LOGS.load(Ordering::Relaxed) != 0 {
        record_armed_layout_change(node);
    }
}

#[inline(never)]
fn record_armed_layout_change(node: NodeId) {
    crate::render_state::with_current_semantics_layout_log(|log| log.record_if_armed(node));
}

#[cfg(test)]
#[path = "tests/semantics_layout_log_tests.rs"]
mod tests;
