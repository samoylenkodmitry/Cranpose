// What a poll of the platform pointer does to a gesture of the primary
// window.

use winit::dpi::PhysicalPosition;

use super::NativeWindowPointerState;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PrimaryPointerGesturePollAction {
    Inactive,
    Pressed(NativeWindowPointerState),
    ReleaseAt(PhysicalPosition<f64>),
}

// The poll of an active gesture that no robot drives: `pointer` queries the
// platform only for such a gesture.
pub(super) fn primary_pointer_gesture_poll_action(
    active_primary_gesture: bool,
    synthetic_primary_down: bool,
    pointer: impl FnOnce() -> Option<NativeWindowPointerState>,
) -> PrimaryPointerGesturePollAction {
    if !active_primary_gesture || synthetic_primary_down {
        return PrimaryPointerGesturePollAction::Inactive;
    }

    match pointer() {
        Some(pointer) if pointer.primary_down => PrimaryPointerGesturePollAction::Pressed(pointer),
        Some(pointer) => PrimaryPointerGesturePollAction::ReleaseAt(pointer.position),
        None => PrimaryPointerGesturePollAction::Inactive,
    }
}
