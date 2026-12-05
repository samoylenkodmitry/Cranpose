//! The stacking a declared [`WindowLevel`] asks of a desktop window: winit's
//! level, and what winit leaves out for an overlay on macOS, Windows and X11.

use std::sync::Arc;

use winit::window::{Window, WindowLevel as WinitWindowLevel};

use super::x11_window_client::NativeWindowPlatformProbe;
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

// Gives a window just created at `level` what its winit attributes leave
// out.
pub(super) fn apply_on_creation(
    probe: &NativeWindowPlatformProbe,
    window: &Arc<dyn Window>,
    level: WindowLevel,
) {
    if level == WindowLevel::Overlay {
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
    // Wayland windows have no X11 id and no say over their stacking.
    let Some(id) = super::x11_window_client::native_window_x11_id(window) else {
        return;
    };
    if probe
        .probe_x11_window_client(|client| client.set_overlay_state(id, level))
        .flatten()
        .is_none()
    {
        log::warn!("cranpose: the X server did not take the overlay state of a window");
    }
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
