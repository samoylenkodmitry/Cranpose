//! Puts a native window on the screen. An X11 window manager reads the level
//! and the focus that a window wants as it maps the window, so the window is
//! created hidden there and shown once it declares both.

use std::sync::Arc;

use winit::window::Window;

use super::x11_window_client::NativeWindowPlatformProbe;
use crate::WindowLevel;

// Whether winit puts a window on the screen as it creates it. The attributes
// of the window say all that matters on the platforms where it does.
pub(super) const WINIT_SHOWS_NEW_WINDOWS: bool = !cfg!(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
));

// Whether a window asks for the focus as it comes up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FocusOnShow {
    Take,
    Leave,
}

impl From<bool> for FocusOnShow {
    fn from(takes_focus: bool) -> Self {
        if takes_focus { Self::Take } else { Self::Leave }
    }
}

// Shows a window just created, unless winit did.
pub(super) fn show_created(
    probe: &NativeWindowPlatformProbe,
    window: &Arc<dyn Window>,
    level: WindowLevel,
    focus: FocusOnShow,
) {
    if !WINIT_SHOWS_NEW_WINDOWS {
        declare(probe, window, level, focus);
        window.set_visible(true);
    }
}

// Shows a window that was hidden. The X11 window manager forgot its level
// when it went away, and the platform decides on the focus.
pub(super) fn show_again(
    probe: &NativeWindowPlatformProbe,
    window: &Arc<dyn Window>,
    level: WindowLevel,
) {
    declare(probe, window, level, FocusOnShow::Take);
    window.set_visible(true);
}

#[cfg(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
))]
fn declare(
    probe: &NativeWindowPlatformProbe,
    window: &Arc<dyn Window>,
    level: WindowLevel,
    focus: FocusOnShow,
) {
    probe.ask_for_window(window, "level and focus", |client, id| {
        client.declare_before_map(id, level, focus)
    });
}

#[cfg(not(all(
    target_os = "linux",
    not(target_arch = "wasm32"),
    feature = "desktop-x11"
)))]
fn declare(
    _probe: &NativeWindowPlatformProbe,
    _window: &Arc<dyn Window>,
    _level: WindowLevel,
    _focus: FocusOnShow,
) {
}
