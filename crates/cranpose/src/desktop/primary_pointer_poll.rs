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

// What a poll that finds `pointer` does to an active gesture that no robot
// drives.
pub(super) fn primary_pointer_gesture_poll_action(
    pointer: Option<NativeWindowPointerState>,
) -> PrimaryPointerGesturePollAction {
    match pointer {
        Some(pointer) if pointer.primary_down => PrimaryPointerGesturePollAction::Pressed(pointer),
        Some(pointer) => PrimaryPointerGesturePollAction::ReleaseAt(pointer.position),
        None => PrimaryPointerGesturePollAction::Inactive,
    }
}
