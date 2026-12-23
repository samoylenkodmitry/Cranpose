//! The stacking a declared [`WindowLevel`] asks of a desktop window: winit's
//! level, and what winit leaves out for an overlay on macOS, Windows and X11.

use std::sync::Arc;

use winit::window::{Window, WindowLevel as WinitWindowLevel};

use super::{
    native_window_show::WINIT_SHOWS_NEW_WINDOWS, x11_window_client::NativeWindowPlatformProbe,
};
use crate::WindowLevel;

pub(super) fn winit_level(level: WindowLevel) -> WinitWindowLevel {
    match level {
        WindowLevel::Normal => WinitWindowLevel::Normal,
        WindowLevel::AlwaysOnTop | WindowLevel::Overlay => WinitWindowLevel::AlwaysOnTop,
    }
}

// Moves a live window to `level`.
pub(super) fn apply(
    probe: &NativeWindowPlatformProbe,
    window: &Arc<dyn Window>,
    level: WindowLevel,
) {
    window.set_window_level(winit_level(level));
    set_overlay(probe, window, level);
}

// Gives a window that winit showed as it created it at `level` what its
// attributes leave out.
pub(super) fn apply_on_creation(
    probe: &NativeWindowPlatformProbe,
    window: &Arc<dyn Window>,
    level: WindowLevel,
) {
    if WINIT_SHOWS_NEW_WINDOWS && level == WindowLevel::Overlay {
        set_overlay(probe, window, level);
    }
}

#[cfg(target_os = "macos")]
fn set_overlay(_probe: &NativeWindowPlatformProbe, window: &Arc<dyn Window>, level: WindowLevel) {
    super::macos_window::set_level(window.as_ref(), level);
}

#[cfg(target_os = "windows")]
fn set_overlay(_probe: &NativeWindowPlatformProbe, window: &Arc<dyn Window>, level: WindowLevel) {
    use winit::platform::windows::WindowExtWindows;

    window.set_skip_taskbar(level == WindowLevel::Overlay);
}

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
fn set_overlay(probe: &NativeWindowPlatformProbe, window: &Arc<dyn Window>, level: WindowLevel) {
    probe.ask_for_window(window, "overlay state", |client, id| {
        client.request_overlay_states(id, level)
    });
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    all(
        target_os = "linux",
        not(target_arch = "wasm32"),
        feature = "desktop-x11"
    )
)))]
fn set_overlay(_probe: &NativeWindowPlatformProbe, _window: &Arc<dyn Window>, _level: WindowLevel) {
}
