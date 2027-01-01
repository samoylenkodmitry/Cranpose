//! SwipeToDismiss composable
//!
//! Mirrors Jetpack Compose's `SwipeToDismissBox` (Material) in spirit: wraps
//! content that can be dragged horizontally; releasing past a threshold
//! animates the content off-screen and fires `on_dismiss`, otherwise the
//! content springs back into place.
//!
//! # Gesture disambiguation
//!
//! The drag capture mirrors the axis-locking rules of the scroll modifier so
//! a `SwipeToDismiss` row inside a vertical `LazyColumn` coexists with the
//! list scroll (children receive pointer events before ancestors):
//!
//! - the swipe captures the gesture only once the *horizontal* travel exceeds
//!   the drag slop while dominating the vertical travel; from then on events
//!   are consumed so the parent scroll abandons the gesture;
//! - a decisively *vertical* start locks the swipe out for the rest of the
//!   gesture, leaving every event unconsumed for the parent to scroll;
//! - taps (no travel beyond the slop) consume nothing, so clickable rows
//!   keep working.

mod controller;
mod spec;
mod widget;

#[cfg(test)]
use std::{cell::Cell, rc::Rc};

#[cfg(test)]
use controller::{
    SwipeAxisDecision, SwipeToDismissController, clamp_offset, decide_axis, dismissal_target,
    handle_swipe_event, swipe_gesture_modifier,
};
pub use spec::{
    SwipeDismissDirection, SwipeDismissSide, SwipeDismissState, SwipeToDismissSpec,
    rememberSwipeDismissState,
};
#[cfg(test)]
use widget::dismiss_semantics;
pub use widget::{SwipeToDismiss, SwipeToDismissBox};

#[cfg(test)]
use crate::modifier::{Modifier, PointerEvent, PointerEventKind};

#[cfg(test)]
#[path = "../tests/swipe_to_dismiss_tests.rs"]
mod tests;
