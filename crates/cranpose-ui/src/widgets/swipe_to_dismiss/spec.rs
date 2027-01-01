use std::{cell::RefCell, rc::Rc};

use cranpose_core::{Owned, RuntimeHandle, with_current_composer};
use cranpose_ui_graphics::float::is_finite_positive;

use super::controller::SwipeToDismissController;

/// Which edge the dismiss background is revealed on, i.e. the side the row is
/// being swiped away from. Passed to the [`SwipeToDismissSpec::with_background`]
/// closure so its label/icon can follow the swipe direction instead of being
/// pinned to one side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeDismissSide {
    /// The row is moving right (offset > 0); the background shows on the leading
    /// (start / left-in-LTR) edge.
    Start,
    /// The row is moving left (offset < 0); the background shows on the trailing
    /// (end / right-in-LTR) edge.
    End,
}

/// Directions accepted by a swipe-dismiss container.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwipeDismissDirection {
    /// The row can be swiped to either side.
    #[default]
    Both,
    /// The row can be swiped only to the right, from the start edge toward the end edge.
    StartToEnd,
    /// The row can be swiped only to the left, from the end edge toward the start edge.
    EndToStart,
}

// Boxed confirmation callback invoked when a swipe crosses the dismiss threshold.
pub(super) type ConfirmDismissFn = Rc<dyn Fn(SwipeDismissSide) -> bool>;

// Boxed background closure, invoked each frame with the current
// `SwipeDismissSide` so the reveal can follow the swipe direction.
pub(super) type BackgroundFn = Rc<RefCell<dyn FnMut(SwipeDismissSide)>>;

/// Configuration for [`super::SwipeToDismiss`].
#[derive(Clone)]
pub struct SwipeToDismissSpec {
    /// Fraction of the content width the offset must exceed on release for
    /// the row to dismiss (default `0.5`). Clamped to `(0, 1]`.
    pub threshold_fraction: f32,
    /// Maximum fraction of the content width the row may be dragged in either
    /// direction (default `1.0`). Clamped to `(0, 1]`. Lower values (e.g. `0.3`)
    /// cap displacement for non-destructive swipe actions like swipe-to-reply.
    pub max_offset_fraction: f32,
    pub(super) confirm_dismiss: Option<ConfirmDismissFn>,
    pub(super) background: Option<BackgroundFn>,
    /// Identity of the wrapped content (e.g. the row's database id). When a
    /// composition slot is reused for a DIFFERENT item — unkeyed lazy-list
    /// rows all shift up after a removal — the remembered swipe state must
    /// not leak onto the new item: without a key, the next row inherits the
    /// dismissed row's displacement, revealed background and collapsed
    /// height ("items go shuffled, red boxes stick").
    ///
    /// Inside a keyed lazy list this is filled in from the item's own key, so
    /// a row states its identity once, where the list already states it. Set it
    /// explicitly only for a row that is not a lazy item, or whose identity is
    /// not the one the list is keyed by.
    pub key: Option<u64>,
    /// Caller-owned swipe state, from [`rememberSwipeDismissState`].
    ///
    /// Supply one to read the swipe as it happens — a label that fades in with
    /// it, a count of what is about to go, an undo bar after it lands — or to
    /// return a row to rest from elsewhere on the screen. Left unset, the row
    /// owns its own state.
    pub state: Option<SwipeDismissState>,
    /// Directions in which the row can be swiped. Defaults to `Both`.
    pub direction: SwipeDismissDirection,
    /// Width, in logical pixels, of the strip along the edges where a swipe may begin. `None` lets
    /// a swipe begin anywhere in the row.
    pub edge_width: Option<f32>,
    /// Whether the row's height collapses to zero after it is dismissed. Defaults to `true`.
    pub collapse_after_dismiss: bool,
    /// Whether the content returns to rest once `on_dismiss` has fired
    /// (default `false`).
    ///
    /// A dismissed ROW is about to be removed by its host, so it stays off
    /// screen and the host drops it. A full-content NAVIGATION dismissal is
    /// not that: the gesture means "go up one level", and the host may
    /// legitimately answer by staying composed -- back out of a pause overlay
    /// and the game underneath resumes in the same root composable. Left off
    /// screen, that content never comes back, and since
    /// [`super::SwipeToDismissBox`] owns its state internally the application has no
    /// handle to call [`SwipeDismissState::reset`] on. The screen is then
    /// blank, taps land on nothing, and further back gestures neither redraw
    /// nor leave.
    pub reset_after_dismiss: bool,
    /// Whether the row responds to swipes. Defaults to `true`.
    pub enabled: bool,
}

impl SwipeToDismissSpec {
    /// Creates a spec with a threshold of one half, swipes in both directions, collapse after
    /// dismissal and no background.
    pub fn new() -> Self {
        Self {
            threshold_fraction: 0.5,
            max_offset_fraction: 1.0,
            confirm_dismiss: None,
            background: None,
            key: None,
            state: None,
            direction: SwipeDismissDirection::Both,
            edge_width: None,
            collapse_after_dismiss: true,
            reset_after_dismiss: false,
            enabled: true,
        }
    }

    /// Declares the identity of the wrapped content. When the key changes,
    /// the swipe state resets to rest — the new item starts untouched.
    ///
    /// A row inside a keyed lazy list already has an identity and does not
    /// need this.
    pub fn with_key(mut self, key: u64) -> Self {
        self.key = Some(key);
        self
    }

    /// Uses caller-owned swipe state, so the swipe can be read and reset from
    /// outside the row.
    pub fn with_state(mut self, state: SwipeDismissState) -> Self {
        self.state = Some(state);
        self
    }

    /// Sets the dismiss threshold as a fraction of the content width.
    pub fn with_threshold_fraction(mut self, fraction: f32) -> Self {
        self.threshold_fraction = fraction;
        self
    }

    /// Sets the maximum drag travel as a fraction of the content width.
    pub fn with_max_offset_fraction(mut self, fraction: f32) -> Self {
        self.max_offset_fraction = fraction;
        self
    }

    /// Sets a confirmation predicate invoked with the triggered [`SwipeDismissSide`]
    /// when a swipe is released past [`Self::threshold_fraction`], mirroring
    /// Jetpack Compose's `SwipeToDismissBox` `confirmValueChange`.
    ///
    /// Returning `false` runs any side effect in the callback and immediately
    /// springs the content back to rest without dismissing or collapsing it.
    pub fn with_confirm_dismiss(
        mut self,
        confirm: impl Fn(SwipeDismissSide) -> bool + 'static,
    ) -> Self {
        self.confirm_dismiss = Some(Rc::new(confirm));
        self
    }

    /// Sets the background content revealed behind the swiped row. The closure
    /// receives the [`SwipeDismissSide`] the row is currently being swiped
    /// toward, so it can align its label/icon to the revealed edge.
    pub fn with_background(mut self, background: impl FnMut(SwipeDismissSide) + 'static) -> Self {
        self.background = Some(Rc::new(RefCell::new(background)));
        self
    }

    /// Sets the directions in which the row can be swiped.
    pub fn with_direction(mut self, direction: SwipeDismissDirection) -> Self {
        self.direction = direction;
        self
    }

    /// Limits the start of a swipe to the strip of `width` logical pixels along the row's edges.
    /// Negative values count as zero.
    pub fn from_edge(mut self, width: f32) -> Self {
        self.edge_width = Some(width.max(0.0));
        self
    }

    /// Sets whether the content returns to rest after `on_dismiss` has fired.
    pub fn with_reset_after_dismiss(mut self, reset: bool) -> Self {
        self.reset_after_dismiss = reset;
        self
    }

    /// Sets whether the row's height collapses to zero after it is dismissed.
    pub fn with_collapse_after_dismiss(mut self, collapse: bool) -> Self {
        self.collapse_after_dismiss = collapse;
        self
    }

    /// Sets whether the row responds to swipes.
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl Default for SwipeToDismissSpec {
    fn default() -> Self {
        Self::new()
    }
}

/// A row's swipe, as the application can see it.
///
/// A dismissable row is not only a callback: an application shows a delete
/// label that fades in with the swipe, a counter of what is about to go, or an
/// undo bar once a row has left. All of that needs the swipe itself, not just
/// its ending, so the same state the widget drives is readable from outside it.
///
/// Cloning shares one row's state. Hold it with [`rememberSwipeDismissState`]
/// and hand it to [`SwipeToDismissSpec::with_state`].
#[derive(Clone)]
pub struct SwipeDismissState {
    pub(super) controller: Rc<SwipeToDismissController>,
}

impl PartialEq for SwipeDismissState {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.controller, &other.controller)
    }
}

impl SwipeDismissState {
    fn new(runtime: RuntimeHandle) -> Self {
        Self {
            controller: SwipeToDismissController::new(runtime),
        }
    }

    /// How far the row is displaced, in logical pixels: positive towards the
    /// start edge, negative towards the end. Reactive.
    pub fn offset(&self) -> f32 {
        self.controller.current_offset()
    }

    /// How far through a dismissal the row is, in `0..=1`, against the same
    /// threshold a release is judged by. `1.0` means letting go now dismisses.
    ///
    /// Zero before the row has been measured — a fraction of an unknown width
    /// would be a guess.
    pub fn progress(&self) -> f32 {
        let width = self.controller.width_px.get();
        if !is_finite_positive(width) {
            return 0.0;
        }
        let threshold = width * self.controller.threshold_fraction.get();
        if threshold <= 0.0 {
            return 0.0;
        }
        (self.offset().abs() / threshold).clamp(0.0, 1.0)
    }

    /// The edge the background is revealed on, or `None` while the row is at
    /// rest and no edge is showing.
    pub fn side(&self) -> Option<SwipeDismissSide> {
        (self.offset() != 0.0).then(|| self.controller.revealed_side())
    }

    /// Whether the row is away from rest — dragged, springing back, or leaving.
    /// Reactive.
    pub fn is_displaced(&self) -> bool {
        self.controller.revealed()
    }

    /// Whether this row has been dismissed. Reactive.
    pub fn is_dismissed(&self) -> bool {
        self.controller.dismissed.value()
    }

    /// Returns the row to rest without dismissing it — an undo, or a screen
    /// closing a menu the swipe opened.
    pub fn reset(&self) {
        self.controller.reset_to_rest();
    }
}

/// Remembers the swipe state for one row.
///
/// Inside a keyed lazy list the state is keyed by the item, so a row removed
/// from the middle does not leave its displacement on the row that moves up
/// into its slot.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberSwipeDismissState() -> SwipeDismissState {
    let caller = cranpose_core::caller_location_key();
    let state = with_current_composer(|composer| {
        let runtime = composer.runtime_handle();
        let owned: Owned<SwipeDismissState> =
            composer.remember_at(caller, || SwipeDismissState::new(runtime));
        owned.with(SwipeDismissState::clone)
    });
    let identity = crate::lazy_item::lazy_item_key();
    if state.controller.identity.get() != identity {
        state.controller.reset_to_rest();
        state.controller.identity.set(identity);
    }
    state
}
