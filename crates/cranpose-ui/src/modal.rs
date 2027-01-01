//! The stack of modal surfaces that are open right now.
//!
//! Modality is a user-interface fact — a dialog is open, everything behind it
//! is inert — while the back gesture is a platform one. This registry is where
//! they meet: dialogs push themselves on while they are composed, and the
//! application shell asks the innermost one to close when the platform reports
//! a back request. Nothing outside the framework registers or dispatches.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    CompositionLocal, MutableState, OwnedMutableState, compositionLocalOf, try_mutableStateOf,
};

use crate::composable;

struct ModalEntry {
    id: u64,
    on_back: Rc<dyn Fn()>,
}

// Content of the modal surface at `depth` that follows its back gesture.
struct BackFollower {
    id: u64,
    depth: usize,
    on_progress: Rc<dyn Fn(Option<f32>)>,
}

pub(crate) struct ModalState {
    entries: RefCell<Vec<ModalEntry>>,
    followers: RefCell<Vec<BackFollower>>,
    next_id: Cell<u64>,
    depth: RefCell<Option<OwnedMutableState<usize>>>,
}

impl ModalState {
    pub(crate) fn new() -> Self {
        Self {
            entries: RefCell::new(Vec::new()),
            followers: RefCell::new(Vec::new()),
            next_id: Cell::new(1),
            depth: RefCell::new(None),
        }
    }

    fn take_id(&self) -> u64 {
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        id
    }

    fn depth_state(&self) -> Option<MutableState<usize>> {
        let mut state = self.depth.borrow_mut();
        if state.is_none() {
            *state = try_mutableStateOf(self.entries.borrow().len())
                .map(|depth| MutableState::retain(&depth));
        }
        state.as_ref().map(OwnedMutableState::handle)
    }

    fn publish_depth(&self) {
        let depth = self.entries.borrow().len();
        let state = self.depth.borrow().as_ref().map(OwnedMutableState::handle);
        if let Some(state) = state
            && state.get() != depth
        {
            state.set(depth);
        }
    }
}

/// Keeps a modal surface on the stack until it is dropped.
pub struct ModalRegistration {
    id: u64,
    depth: usize,
    app_context: crate::render_state::AppContextId,
}

impl Drop for ModalRegistration {
    fn drop(&mut self) {
        crate::render_state::enter_app_context_by_id(self.app_context, || {
            crate::render_state::with_modal_state(|state| {
                state
                    .entries
                    .borrow_mut()
                    .retain(|entry| entry.id != self.id);
                state.publish_depth();
            });
            crate::text_field_focus::clear_focus_for_closed_modal(self.depth);
        });
    }
}

/// Pushes a modal surface onto the stack. The innermost registration is the one
/// [`dispatch_modal_back`] asks to close.
/// The registration belongs to the current [`crate::AppContext`].
pub fn register_modal(on_back: Rc<dyn Fn()>) -> ModalRegistration {
    let app_context = crate::render_state::current_app_context_id();
    crate::render_state::with_modal_state(|state| {
        let id = state.take_id();
        state.entries.borrow_mut().push(ModalEntry { id, on_back });
        let depth = state.entries.borrow().len();
        state.publish_depth();
        ModalRegistration {
            id,
            depth,
            app_context,
        }
    })
}

/// How many modal surfaces are open. Reading this in a composable subscribes to
/// it, so the reader recomposes when a modal opens or closes.
pub fn modal_depth() -> usize {
    crate::render_state::with_modal_state(|state| {
        state
            .depth_state()
            .map_or_else(|| state.entries.borrow().len(), |depth| depth.get())
    })
}

pub(crate) fn current_modal_depth() -> usize {
    crate::render_state::with_modal_state(|state| state.entries.borrow().len())
}

/// Whether any modal surface is currently registered without subscribing
/// composition to modal depth changes.
pub fn has_open_modal() -> bool {
    current_modal_depth() > 0
}

/// CompositionLocal carrying the modal depth at which content is being
/// composed: zero outside any dialog, or the depth of the innermost dialog
/// that encloses the current composition.
///
/// A modal provides this to its own content, set to the depth its own
/// [`register_modal`] registration occupies (see [`ModalRegistration`]).
/// Text fields read it and hand it to their focus request, so a field behind
/// an open dialog — whose read of this local stays at a shallower depth —
/// can be told apart from one inside it.
///
/// The same `CompositionLocal` instance is returned on every call (cached per
/// thread), so the modal that provides it and the field that reads it observe
/// one shared local.
pub fn local_modal_depth() -> CompositionLocal<usize> {
    crate::environment_locals::cached_local(
        |locals| &locals.modal_depth,
        || compositionLocalOf(|| 0usize),
    )
}

/// Asks the innermost modal surface to close.
///
/// Returns whether a modal took the request. A modal that chooses not to close
/// still takes it, because the screen behind a modal must not react to a back
/// gesture aimed at the modal.
pub fn dispatch_modal_back() -> bool {
    let innermost = crate::render_state::with_modal_state(|state| {
        state
            .entries
            .borrow()
            .last()
            .map(|entry| Rc::clone(&entry.on_back))
    });
    match innermost {
        Some(on_back) => {
            on_back();
            true
        }
        None => false,
    }
}

/// Follows an interactive back gesture over the modal surface this content is
/// in, such as the edge swipe of iOS: Compose's `PredictiveBackHandler` in a
/// dialog. `on_progress` receives how far the gesture went, from 0 to 1, and
/// `None` once the user let go without going back. A gesture that goes back
/// ends in the surface's own dismissal. Content outside a modal surface
/// receives nothing.
#[composable]
pub fn ModalBackProgress(on_progress: impl Fn(Option<f32>) + 'static) {
    let depth = local_modal_depth().current();
    let on_progress =
        cranpose_core::rememberUpdatedState::<Rc<dyn Fn(Option<f32>)>>(Rc::new(on_progress));
    cranpose_core::DisposableEffect(depth, move |scope| {
        let app_context = crate::render_state::current_app_context_id();
        let id = crate::render_state::with_modal_state(|state| {
            let id = state.take_id();
            state.followers.borrow_mut().push(BackFollower {
                id,
                depth,
                on_progress: Rc::new(move |progress| (on_progress.value())(progress)),
            });
            id
        });
        scope.on_dispose(move || {
            crate::render_state::enter_app_context_by_id(app_context, || {
                crate::render_state::with_modal_state(|state| {
                    state
                        .followers
                        .borrow_mut()
                        .retain(|follower| follower.id != id);
                });
            });
        })
    });
}

/// Hands the progress of a back gesture to what follows it in the innermost
/// modal surface, and `None` when the gesture ended without going back.
pub fn dispatch_modal_back_progress(progress: Option<f32>) {
    let following: Vec<_> = crate::render_state::with_modal_state(|state| {
        let innermost = state.entries.borrow().len();
        state
            .followers
            .borrow()
            .iter()
            .filter(|follower| follower.depth == innermost && innermost > 0)
            .map(|follower| Rc::clone(&follower.on_progress))
            .collect()
    });
    for on_progress in following {
        on_progress(progress);
    }
}

/// Clears every registration in the current [`crate::AppContext`].
pub fn clear_modals() {
    crate::render_state::with_modal_state(|state| {
        state.entries.borrow_mut().clear();
        state.followers.borrow_mut().clear();
        state.publish_depth();
    });
}

#[cfg(test)]
#[path = "tests/modal_tests.rs"]
mod tests;
