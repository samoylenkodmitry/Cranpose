use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use cranpose_core::{NodeId, collections::map::HashMap};
use cranpose_foundation::FocusState;
use cranpose_ui_graphics::Rect;

use crate::{dirty_node_queue::DirtyNodeQueue, modifier::focus::FocusRestorer};

pub(crate) trait FocusTargetHandle {
    fn set_focus_state(&self, state: FocusState);
}

struct FocusInvalidationManager {
    active_focus_target: Option<NodeId>,
    // At most one for each node that lost focus, the latest last.
    handoffs: Vec<FocusHandoff>,
    focus_targets: HashMap<NodeId, Vec<Rc<dyn FocusTargetHandle>>>,
    // The focus groups, each with its restorer when it restores focus.
    focus_groups: HashMap<NodeId, Option<Rc<FocusRestorer>>>,
    pending_focus_requests: VecDeque<NodeId>,
    dispatching_focus: bool,
}

impl FocusInvalidationManager {
    fn new() -> Self {
        Self {
            active_focus_target: None,
            handoffs: Vec::new(),
            focus_targets: HashMap::default(),
            focus_groups: HashMap::default(),
            pending_focus_requests: VecDeque::new(),
            dispatching_focus: false,
        }
    }

    fn set_active_focus_target(&mut self, node_id: Option<NodeId>) {
        if self.active_focus_target == node_id {
            return;
        }
        for changed in self.active_focus_target.into_iter().chain(node_id) {
            crate::semantics_dispatch::schedule_semantics_invalidation(changed);
        }
        self.active_focus_target = node_id;
        crate::request_render_invalidation();
    }

    fn active_focus_target(&self) -> Option<NodeId> {
        self.active_focus_target
    }

    /// Registers a target on `node_id`; a node's first target makes it
    /// focusable, which its semantics report.
    fn register_focus_target(&mut self, node_id: NodeId, handle: Rc<dyn FocusTargetHandle>) {
        let handles = self.focus_targets.entry(node_id).or_default();
        if handles.is_empty() {
            crate::semantics_dispatch::schedule_semantics_invalidation(node_id);
        }
        handles.push(handle);
    }

    // Answers whether `node_id` held focus as `handle` left it. A node whose
    // last handle leaves gives focus up.
    fn unregister_focus_target(
        &mut self,
        node_id: NodeId,
        handle: &Rc<dyn FocusTargetHandle>,
    ) -> bool {
        let held_focus = self.active_focus_target == Some(node_id);
        let Some(handles) = self.focus_targets.get_mut(&node_id) else {
            return false;
        };
        handles.retain(|existing| !Rc::ptr_eq(existing, handle));
        if handles.is_empty() {
            self.focus_targets.remove(&node_id);
            self.handoffs
                .retain(|handoff| handoff.from != node_id && handoff.to != node_id);
            crate::semantics_dispatch::schedule_semantics_invalidation(node_id);
            if held_focus {
                self.set_active_focus_target(None);
            }
        }
        held_focus
    }

    fn has_focus_target(&self, node_id: NodeId) -> bool {
        self.focus_targets.contains_key(&node_id)
    }

    fn has_focus_targets(&self) -> bool {
        !self.focus_targets.is_empty()
    }

    fn focus_target_handles(&self, node_id: NodeId) -> Vec<Rc<dyn FocusTargetHandle>> {
        self.focus_targets
            .get(&node_id)
            .cloned()
            .unwrap_or_default()
    }

    fn swap_active_focus_target(&mut self, node_id: NodeId) -> Option<NodeId> {
        if self.active_focus_target == Some(node_id) {
            return None;
        }
        let previous = self.active_focus_target;
        self.set_active_focus_target(Some(node_id));
        if let Some(from) = previous {
            self.handoffs.retain(|handoff| handoff.from != from);
            self.handoffs.push(FocusHandoff { from, to: node_id });
        }
        previous
    }

    fn take_first_focus_request_if_idle(&mut self) -> Option<NodeId> {
        if self.dispatching_focus {
            return None;
        }
        let next = self.pending_focus_requests.pop_front()?;
        self.dispatching_focus = true;
        Some(next)
    }

    fn take_next_focus_request(&mut self) -> Option<NodeId> {
        self.pending_focus_requests.pop_front()
    }

    fn finish_focus_dispatch(&mut self) {
        self.dispatching_focus = false;
    }
}

/// Focus that went from one node straight to another, which asked for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusHandoff {
    /// The node that lost focus.
    pub from: NodeId,
    /// The node that took it.
    pub to: NodeId,
}

/// Hands each focus handoff between two live focus targets to `settle`, the
/// oldest first, and forgets those it answers `true` for. A shell with
/// several windows learns here which node a window held when a node of
/// another window took focus.
pub fn settle_focus_handoffs(mut settle: impl FnMut(FocusHandoff) -> bool) {
    let mut handoffs = crate::render_state::with_focus_dispatch(|state| {
        std::mem::take(&mut state.manager.borrow_mut().handoffs)
    });
    handoffs.retain(|&handoff| !settle(handoff));
    crate::render_state::with_focus_dispatch(|state| {
        state.manager.borrow_mut().handoffs = handoffs;
    });
}

pub(crate) struct FocusInvalidationState {
    pub(crate) invalidations: DirtyNodeQueue,
    manager: RefCell<FocusInvalidationManager>,
    order: RefCell<Vec<crate::FocusEntry>>,
    requested_move: std::cell::Cell<Option<crate::FocusDirection>>,
    // Where the target a focus move last reached lay, which an arrow
    // searches from once that target is gone.
    last_focus_rect: std::cell::Cell<Option<Rect>>,
}

impl FocusInvalidationState {
    pub(crate) fn new() -> Self {
        Self {
            invalidations: DirtyNodeQueue::new(),
            manager: RefCell::new(FocusInvalidationManager::new()),
            order: RefCell::new(Vec::new()),
            requested_move: std::cell::Cell::new(None),
            last_focus_rect: std::cell::Cell::new(None),
        }
    }

    pub(crate) fn set_focus_order(&self, entries: Vec<crate::FocusEntry>) {
        *self.order.borrow_mut() = entries;
    }

    pub(crate) fn request_move(&self, direction: crate::FocusDirection) {
        self.requested_move.set(Some(direction));
    }

    pub(crate) fn take_requested_move(&self) -> Option<crate::FocusDirection> {
        self.requested_move.take()
    }

    pub(crate) fn with_focus_order<T>(&self, reader: impl FnOnce(&[crate::FocusEntry]) -> T) -> T {
        reader(&self.order.borrow())
    }

    pub(crate) fn note_focus_rect(&self, node_id: NodeId) {
        let rect = self
            .order
            .borrow()
            .iter()
            .find(|entry| entry.node_id == node_id)
            .map(|entry| entry.rect);
        if rect.is_some() {
            self.last_focus_rect.set(rect);
        }
    }

    fn set_active_focus_target(&self, node_id: Option<NodeId>) {
        self.manager.borrow_mut().set_active_focus_target(node_id);
    }

    pub(crate) fn active_focus_target(&self) -> Option<NodeId> {
        self.manager.borrow().active_focus_target()
    }

    fn register_focus_target(&self, node_id: NodeId, handle: Rc<dyn FocusTargetHandle>) {
        self.manager
            .borrow_mut()
            .register_focus_target(node_id, handle);
    }

    // A focused node that leaves loses focus as `clear_active_focus` takes it
    // away: its handle hears it, so a text field ends its input session and
    // the software keyboard closes. The registry no longer lists the handle,
    // so no other path tells it.
    fn unregister_focus_target(&self, node_id: NodeId, handle: &Rc<dyn FocusTargetHandle>) {
        let held_focus = self
            .manager
            .borrow_mut()
            .unregister_focus_target(node_id, handle);
        if held_focus {
            handle.set_focus_state(FocusState::Inactive);
        }
    }

    pub(crate) fn has_focus_target(&self, node_id: NodeId) -> bool {
        self.manager.borrow().has_focus_target(node_id)
    }

    fn has_focus_targets(&self) -> bool {
        self.manager.borrow().has_focus_targets()
    }

    pub(crate) fn clear_active_focus(&self) -> bool {
        let previous = {
            let mut manager = self.manager.borrow_mut();
            let previous = manager.active_focus_target();
            manager.set_active_focus_target(None);
            previous
        };
        let Some(previous) = previous else {
            return false;
        };
        crate::render_state::schedule_draw_repass(previous);
        let handles = self.manager.borrow().focus_target_handles(previous);
        for handle in handles {
            handle.set_focus_state(FocusState::Inactive);
        }
        true
    }

    pub(crate) fn request_focus(&self, node_id: NodeId) -> bool {
        let accepted = {
            let mut manager = self.manager.borrow_mut();
            if !manager.has_focus_target(node_id) {
                false
            } else {
                manager.pending_focus_requests.push_back(node_id);
                true
            }
        };
        if accepted {
            self.drain_focus_requests();
        }
        accepted
    }

    fn drain_focus_requests(&self) {
        let Some(first) = self.manager.borrow_mut().take_first_focus_request_if_idle() else {
            return;
        };

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut current = first;
            loop {
                self.apply_focus_change(current);
                match self.manager.borrow_mut().take_next_focus_request() {
                    Some(next) => current = next,
                    None => break,
                }
            }
        }));

        self.manager.borrow_mut().finish_focus_dispatch();

        if let Err(payload) = result {
            std::panic::resume_unwind(payload);
        }
    }

    fn apply_focus_change(&self, node_id: NodeId) {
        let previous = self.manager.borrow_mut().swap_active_focus_target(node_id);
        // A node draws its focus look, such as `Modifier::focusable`'s ring,
        // from its focus state, which a draw does not observe.
        if let Some(previous) = previous {
            crate::render_state::schedule_draw_repass(previous);
        }
        crate::render_state::schedule_draw_repass(node_id);

        crate::focus_within::moving_focus(|| {
            if let Some(previous) = previous {
                let losing_handles = self.manager.borrow().focus_target_handles(previous);
                for handle in losing_handles {
                    handle.set_focus_state(FocusState::Inactive);
                }
            }

            let gaining_handles = self.manager.borrow().focus_target_handles(node_id);
            for handle in gaining_handles {
                handle.set_focus_state(FocusState::Active);
            }
        });
    }
}

/// Schedules a focus invalidation for the specified node.
///
/// This is called automatically when focus modifiers invalidate
/// and mirrors Kotlin's `FocusInvalidationManager.scheduleInvalidation`.
pub fn schedule_focus_invalidation(node_id: NodeId) {
    crate::render_state::with_focus_dispatch(|state| state.invalidations.schedule(node_id));
}

/// Returns true if any focus invalidations are pending.
pub fn has_pending_focus_invalidations() -> bool {
    crate::render_state::require_current_app_context("focus dispatch access")
        .has_pending_focus_invalidations()
}

/// Sets the currently active focus target.
///
/// This mirrors Kotlin's `FocusOwner.activeFocusTargetNode` and allows
/// the focus system to track which node currently has focus.
pub fn set_active_focus_target(node_id: Option<NodeId>) {
    crate::render_state::with_focus_dispatch(|state| state.set_active_focus_target(node_id));
}

pub(crate) fn note_focus_rect(node_id: NodeId) {
    crate::render_state::with_focus_dispatch(|state| state.note_focus_rect(node_id));
}

pub(crate) fn last_focus_rect() -> Option<Rect> {
    crate::render_state::with_focus_dispatch(|state| state.last_focus_rect.get())
}

/// Returns the currently active focus target, if any.
pub fn active_focus_target() -> Option<NodeId> {
    crate::render_state::require_current_app_context("focus dispatch access").active_focus_target()
}

pub(crate) fn register_focus_group(node_id: NodeId, restorer: Option<Rc<FocusRestorer>>) {
    crate::render_state::with_focus_dispatch(|state| {
        state
            .manager
            .borrow_mut()
            .focus_groups
            .insert(node_id, restorer);
    });
}

pub(crate) fn unregister_focus_group(node_id: NodeId) {
    crate::render_state::with_focus_dispatch(|state| {
        state.manager.borrow_mut().focus_groups.remove(&node_id);
    });
}

pub(crate) fn is_focus_group(node_id: NodeId) -> bool {
    crate::render_state::with_focus_dispatch(|state| {
        state.manager.borrow().focus_groups.contains_key(&node_id)
    })
}

pub(crate) fn focus_restorer(node_id: NodeId) -> Option<Rc<FocusRestorer>> {
    crate::render_state::with_focus_dispatch(|state| {
        state
            .manager
            .borrow()
            .focus_groups
            .get(&node_id)
            .cloned()
            .flatten()
    })
}

pub(crate) fn register_focus_target(node_id: NodeId, handle: Rc<dyn FocusTargetHandle>) {
    crate::render_state::with_focus_dispatch(|state| state.register_focus_target(node_id, handle));
}

pub(crate) fn unregister_focus_target(node_id: NodeId, handle: &Rc<dyn FocusTargetHandle>) {
    crate::render_state::with_focus_dispatch(|state| {
        state.unregister_focus_target(node_id, handle);
    });
}

#[cfg(test)]
pub(crate) fn request_focus(node_id: NodeId) -> bool {
    crate::render_state::with_focus_dispatch(|state| state.request_focus(node_id))
}

/// Whether `node_id` registered a focus target in this app context.
pub(crate) fn has_focus_target(node_id: NodeId) -> bool {
    crate::render_state::with_focus_dispatch(|state| state.has_focus_target(node_id))
}

/// Whether any node registered a focus target in this app context: with
/// none, no search for a target to focus can find one.
pub fn has_focus_targets() -> bool {
    crate::render_state::with_focus_dispatch(FocusInvalidationState::has_focus_targets)
}

pub(crate) fn request_focus_in_context(node_id: NodeId) -> bool {
    let Some(app_context) = crate::render_state::current_app_context_id_opt() else {
        return false;
    };
    request_focus_for(app_context, node_id).unwrap_or(false)
}

/// Drops focus from the active target and answers whether one held it.
pub(crate) fn clear_active_focus() -> bool {
    crate::render_state::with_focus_dispatch(FocusInvalidationState::clear_active_focus)
}

pub(crate) fn request_focus_for(
    app_context: crate::render_state::AppContextId,
    node_id: NodeId,
) -> Option<bool> {
    crate::render_state::with_focus_dispatch_by_app_context(app_context, |state| {
        state.request_focus(node_id)
    })
}

/// Processes all pending focus invalidations.
///
/// The host (e.g., app shell or layout engine) should call this after
/// composition/layout to service focus invalidations without forcing
/// measure/layout passes.
pub fn process_focus_invalidations<F>(processor: F)
where
    F: FnMut(NodeId),
{
    crate::render_state::with_focus_dispatch(|state| state.invalidations.process(processor));
}

/// Clears all pending focus invalidations without processing them.
pub fn clear_focus_invalidations() {
    crate::render_state::with_focus_dispatch(|state| state.invalidations.clear());
}

#[cfg(test)]
#[path = "tests/focus_dispatch_tests.rs"]
mod tests;

/// Records how focus last moved: true after Tab or an arrow key, false after
/// a pointer press. A [`Modifier::focusable`](crate::Modifier::focusable)
/// draws its ring only while this is true. Returns whether the value changed,
/// so the caller can ask for a redraw.
pub fn set_keyboard_focus_visible(visible: bool) -> bool {
    let changed = crate::thread_state::cells(|cells| {
        cells.keyboard_focus_visible.replace(visible) != visible
    });
    if changed
        && let Some(focused) = crate::render_state::current_app_context()
            .and_then(|context| context.active_focus_target())
    {
        crate::render_state::schedule_draw_repass(focused);
    }
    changed
}

/// Whether the keyboard, and not a pointer, made the last focus move.
pub fn keyboard_focus_visible() -> bool {
    crate::thread_state::cells(|cells| cells.keyboard_focus_visible.get())
}
