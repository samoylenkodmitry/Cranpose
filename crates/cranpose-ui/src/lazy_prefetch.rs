use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

use cranpose_core::NodeId;
use web_time::Instant;

use crate::render_state::{current_app_context, require_current_app_context};

pub(crate) struct LazyPrefetchState {
    // The time source the costs below are read from.
    now: Cell<fn() -> Instant>,
    requests: RefCell<Vec<NodeId>>,
    idle_pass: Cell<bool>,
    item_cost_nanos: Cell<u64>,
    pass_cost_nanos: Cell<u64>,
    pass_list_count: Cell<u64>,
    /// Root nodes of the items idle prefetch passes composed, whose modifier
    /// slices [`warm_prefetched_slices`] builds.
    prefetched: RefCell<Vec<NodeId>>,
}

impl LazyPrefetchState {
    pub(crate) fn new() -> Self {
        Self {
            now: Cell::new(Instant::now),
            requests: RefCell::default(),
            idle_pass: Cell::default(),
            item_cost_nanos: Cell::default(),
            pass_cost_nanos: Cell::default(),
            pass_list_count: Cell::default(),
            prefetched: RefCell::default(),
        }
    }
}

/// Sets the time source the idle prefetch costs are read from on this
/// thread's app: the cost of composing a lazy list item and of an idle
/// prefetch pass, which [`lazy_prefetch_pass_cost`] budgets with, and the
/// instant [`lazy_prefetch_now`] gives. It is the monotonic clock until set.
pub fn set_lazy_prefetch_clock(now: fn() -> Instant) {
    with_state(|state| state.now.set(now));
}

/// The current instant of the time source the idle prefetch costs are read
/// from ([`set_lazy_prefetch_clock`]): an idle window's deadline is an
/// instant of it.
pub fn lazy_prefetch_now() -> Instant {
    with_state(|state| state.now.get()())
}

/// Says whether the shell on this thread runs idle prefetch passes between
/// frames, as [`with_lazy_prefetch_pass`] describes. Where they run, a list
/// leaves to them the new items beyond its viewport that its scroll does not
/// reach within two frames, all of them at rest; where they do not, it
/// composes them in its frame. Call it before the shell's first composition.
pub fn set_idle_prefetch_passes(run: bool) {
    crate::thread_state::cells(|cells| cells.idle_prefetch_passes.set(run));
}

pub(crate) fn idle_prefetch_passes_run() -> bool {
    crate::thread_state::cells(|cells| cells.idle_prefetch_passes.get())
}

fn with_state<R>(f: impl FnOnce(&LazyPrefetchState) -> R) -> R {
    let context = require_current_app_context("lazy prefetch access");
    f(context.lazy_prefetch())
}

pub(crate) fn request_lazy_prefetch(node_id: NodeId) {
    with_state(|state| {
        let mut requests = state.requests.borrow_mut();
        if !requests.contains(&node_id) {
            requests.push(node_id);
        }
    });
}

pub(crate) fn in_lazy_prefetch_pass() -> bool {
    current_app_context().is_some_and(|context| context.lazy_prefetch().idle_pass.get())
}

// The time since `start`, an instant of `lazy_prefetch_now`.
pub(crate) fn elapsed_since(start: Instant) -> Duration {
    lazy_prefetch_now().saturating_duration_since(start)
}

// Records the cost of the item whose composition started at `started`, an
// instant of `lazy_prefetch_now`.
pub(crate) fn record_lazy_item_cost(started: Instant) {
    with_state(|state| {
        let cost = state.now.get()().saturating_duration_since(started);
        let sample = u64::try_from(cost.as_nanos()).unwrap_or(u64::MAX);
        let previous = state.item_cost_nanos.get();
        let blended = if previous == 0 {
            sample
        } else {
            previous.saturating_mul(3).saturating_add(sample) / 4
        };
        state.item_cost_nanos.set(blended);
    });
}

/// Notes the root nodes of an item an idle prefetch pass composed.
pub(crate) fn note_prefetched_item(nodes: &[NodeId]) {
    with_state(|state| state.prefetched.borrow_mut().extend_from_slice(nodes));
}

/// Builds the modifier slices of the items idle prefetch passes composed
/// since the last call, and of every node under them. A node's slices are
/// built the first time a frame draws it, which for a list's rows put that
/// work in the frame each row entered the screen. Call it after an idle
/// prefetch pass, while waiting for the next frame.
pub fn warm_prefetched_slices(applier: &mut cranpose_core::MemoryApplier) {
    let mut stack = with_state(|state| std::mem::take(&mut *state.prefetched.borrow_mut()));
    while let Some(id) = stack.pop() {
        let layout = applier.with_node::<crate::widgets::nodes::LayoutNode, _>(id, |node| {
            let _ = node.modifier_slices_snapshot();
            stack.extend_from_slice(&node.children);
        });
        if layout.is_err() {
            let _ = applier.with_node::<crate::subcompose_layout::SubcomposeLayoutNode, _>(
                id,
                |node| {
                    let _ = node.modifier_slices_snapshot();
                    node.with_active_children(|children| stack.extend_from_slice(children));
                },
            );
        }
    }
    with_state(|state| {
        let mut prefetched = state.prefetched.borrow_mut();
        if prefetched.is_empty() {
            *prefetched = stack;
        }
    });
}

/// Hands `schedule` each lazy list that left an item beyond its viewport
/// uncomposed during a frame, for [`with_lazy_prefetch_pass`] to compose
/// before the next frame, and clears the requests.
pub fn drain_lazy_prefetch_requests(schedule: impl FnMut(NodeId)) {
    with_state(|state| state.requests.borrow_mut().drain(..).for_each(schedule));
}

/// Whether any lazy list waits for an idle prefetch pass.
pub fn has_lazy_prefetch_requests() -> bool {
    with_state(|state| !state.requests.borrow().is_empty())
}

/// Whether an idle prefetch pass may run now: a lazy list waits for one and
/// the next frame owes no measure or layout. A scroll leaves its list a
/// measure for the frame to apply; a pass that took it would scroll the list
/// outside the frame, and the frame, finding the list at rest, would release
/// the items the pass composed ahead.
pub fn lazy_prefetch_pass_due() -> bool {
    let context = require_current_app_context("lazy prefetch access");
    !context.lazy_prefetch().requests.borrow().is_empty()
        && !context.has_pending_measure_repasses()
        && !context.has_pending_layout_repasses()
        && !crate::peek_layout_invalidation()
}

/// Estimates the time needed for the next complete lazy prefetch pass.
///
/// After a pass has run, this uses its full measured duration as a floor and
/// scales it up if more lists are pending. This avoids assuming that shared
/// layout work shrinks with the list count. A later pass refreshes the sample
/// when fewer lists remain. Before the first pass, it falls back to the recent
/// cost of composing and measuring one item per pending list.
pub fn lazy_prefetch_pass_cost() -> Duration {
    with_state(|state| {
        let list_count = u64::try_from(state.requests.borrow().len().max(1)).unwrap_or(u64::MAX);
        let pass_cost = state.pass_cost_nanos.get();
        let measured_list_count = state.pass_list_count.get().max(1);
        let scaled_pass_cost = pass_cost
            .div_ceil(measured_list_count)
            .saturating_mul(list_count);
        let item_cost = state.item_cost_nanos.get().saturating_mul(list_count);
        Duration::from_nanos(pass_cost.max(scaled_pass_cost).max(item_cost))
    })
}

/// Runs `pass`, a layout pass, as an idle prefetch pass: each lazy list it
/// measures composes the next item beyond its viewport that a frame left
/// uncomposed. Records the elapsed duration and pending-list count so a later
/// idle window can budget for layout and slice warming as well as item
/// composition.
pub fn with_lazy_prefetch_pass<R>(pass: impl FnOnce() -> R) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            with_state(|state| state.idle_pass.set(false));
        }
    }
    with_state(|state| state.idle_pass.set(true));
    let _reset = Reset;
    let (list_count, start) =
        with_state(|state| (state.requests.borrow().len().max(1), state.now.get()()));
    let result = pass();
    let list_count = u64::try_from(list_count).unwrap_or(u64::MAX).max(1);
    with_state(|state| {
        let cost = state.now.get()().saturating_duration_since(start);
        let sample = u64::try_from(cost.as_nanos()).unwrap_or(u64::MAX);
        state.pass_cost_nanos.set(sample);
        state.pass_list_count.set(list_count);
    });
    result
}

#[cfg(test)]
#[path = "tests/lazy_prefetch_tests.rs"]
mod tests;
