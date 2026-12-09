// The press of the primary pointer that one window holds while another
// window takes it over.

use std::sync::Arc;

use cranpose_app_shell::RootId;
use winit::{
    dpi::PhysicalPosition,
    event::{ElementState, WindowEvent},
    window::{Window, WindowId as WinitWindowId},
};

use super::{
    NativeWindowPlatformProbe, NativeWindowPointerState, NativeWindowSurface,
    native_window_screen_pointer_physical,
};
use crate::winit_pointer::is_primary_pointer_button;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct HandedPress {
    pub(super) holder: WinitWindowId,
    pub(super) taker: WinitWindowId,
}

impl HandedPress {
    pub(super) fn taker_for(self, holder: WinitWindowId) -> Option<WinitWindowId> {
        (self.holder == holder).then_some(self.taker)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum HeldPressStep {
    Pressed(PhysicalPosition<f64>),
    Moved(PhysicalPosition<f64>),
    Released(PhysicalPosition<f64>),
}

impl HeldPressStep {
    pub(super) fn position(self) -> PhysicalPosition<f64> {
        match self {
            Self::Pressed(position) | Self::Moved(position) | Self::Released(position) => position,
        }
    }
}

pub(super) fn held_press_step(event: &WindowEvent) -> Option<HeldPressStep> {
    match event {
        WindowEvent::PointerButton {
            state: ElementState::Pressed,
            position,
            button,
            ..
        } if is_primary_pointer_button(button) => Some(HeldPressStep::Pressed(*position)),
        WindowEvent::PointerButton {
            state: ElementState::Released,
            position,
            button,
            ..
        } if is_primary_pointer_button(button) => Some(HeldPressStep::Released(*position)),
        WindowEvent::PointerMoved { position, .. } => Some(HeldPressStep::Moved(*position)),
        _ => None,
    }
}

pub(super) fn held_press_after_step(
    held: Option<PhysicalPosition<f64>>,
    step: HeldPressStep,
) -> Option<PhysicalPosition<f64>> {
    match step {
        HeldPressStep::Pressed(position) => Some(position),
        HeldPressStep::Moved(position) => held.map(|_| position),
        HeldPressStep::Released(_) => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct PressToHandOver {
    pub(super) pointer: NativeWindowPointerState,
    pub(super) relayed_by: Option<WinitWindowId>,
}

/// Whose the press is, as the application itself says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PressBelongsHere {
    /// The node that took the press now draws in this window, so the press
    /// came here with it and the window takes it wherever it is on screen.
    ItsNodeMovedHere,
    /// No node of this window took the press. It may still belong here — a
    /// gesture can be carried by a node that stays where it is, as a tab's
    /// drag-and-drop source stays in the strip the tab was pulled out of —
    /// so the pointer and the window's rectangle are all there is to go on.
    AskTheRectangle,
}

pub(super) fn press_belongs_here(holder: Option<RootId>, window: RootId) -> PressBelongsHere {
    match holder == Some(window) {
        true => PressBelongsHere::ItsNodeMovedHere,
        false => PressBelongsHere::AskTheRectangle,
    }
}

pub(super) fn native_window_press_anchor(
    platform_probe: &NativeWindowPlatformProbe,
    native: &NativeWindowSurface,
) -> Option<PhysicalPosition<f64>> {
    let local = native.last_cursor_physical_position?;
    native_window_screen_pointer_physical(platform_probe, &native.window, local)
}

pub(super) fn held_press_on_screen(
    platform_probe: &NativeWindowPlatformProbe,
    window: &Arc<dyn Window>,
    local: PhysicalPosition<f64>,
) -> Option<NativeWindowPointerState> {
    let position = native_window_screen_pointer_physical(platform_probe, window, local)?;
    Some(NativeWindowPointerState {
        position,
        primary_down: true,
    })
}
