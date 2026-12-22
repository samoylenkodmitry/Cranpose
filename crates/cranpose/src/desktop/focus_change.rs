// What a window of the app does when the platform gives it the focus or
// takes it away.

use cranpose_app_shell::{AppShell, RootId, SurfaceMut};
use cranpose_render_wgpu::WgpuRenderer;

use super::{
    NativeWindowPlatformProbe, NativeWindowSurface, cancel_surface_input, native_surface,
    native_window_global_pointer_state,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FocusChange {
    Gained,
    Lost,
}

impl From<bool> for FocusChange {
    fn from(focused: bool) -> Self {
        if focused { Self::Gained } else { Self::Lost }
    }
}

pub(super) fn on_primary_focus(
    platform_probe: &NativeWindowPlatformProbe,
    app: &mut AppShell<WgpuRenderer>,
    change: impl Into<FocusChange>,
) {
    match change.into() {
        FocusChange::Gained => {
            app.set_active_root(RootId::Primary);
            app.refresh_pointer_icon();
        }
        FocusChange::Lost => surface_lost_focus(platform_probe, &mut app.primary()),
    }
}

pub(super) fn on_native_focus(
    platform_probe: &NativeWindowPlatformProbe,
    app: &mut AppShell<WgpuRenderer>,
    native: &NativeWindowSurface,
    change: impl Into<FocusChange>,
) {
    let change = change.into();
    if change == FocusChange::Gained {
        app.set_active_root(native.root_id());
    }
    let Some(mut surface) = native_surface(app, native) else {
        return;
    };
    match change {
        FocusChange::Gained => surface.refresh_pointer_icon(),
        FocusChange::Lost if native.active_drag.is_some() => {}
        FocusChange::Lost => surface_lost_focus(platform_probe, &mut surface),
    }
}

// The keys leave with the focus. A held button does not: the window that got
// the press still gets the moves and the release. The gesture stays only
// where the platform tells the button's state, as the poll of that state then
// ends a gesture whose release went to somebody else. The state itself has no
// say here: the button may be up already with its release still queued.
fn surface_lost_focus(
    platform_probe: &NativeWindowPlatformProbe,
    surface: &mut SurfaceMut<'_, WgpuRenderer>,
) {
    if surface.has_active_primary_gesture()
        && native_window_global_pointer_state(platform_probe).is_some()
    {
        let _: bool = surface.on_ime_preedit("", None);
    } else {
        cancel_surface_input(surface);
    }
}
