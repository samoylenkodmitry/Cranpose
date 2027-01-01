// What a window of the app does when the platform gives it the focus or
// takes it away.

use cranpose_app_shell::{AppShell, RootId, SurfaceMut};
use cranpose_render_wgpu::WgpuRenderer;

use super::{NativeWindowSurface, cancel_surface_input, native_surface};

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

pub(super) fn on_primary_focus(app: &mut AppShell<WgpuRenderer>, change: impl Into<FocusChange>) {
    match change.into() {
        FocusChange::Gained => {
            #[cfg(target_os = "macos")]
            crate::apple::notifier::activated();
            app.set_active_root(RootId::Primary);
            app.refresh_pointer_icon();
        }
        FocusChange::Lost => surface_lost_focus(&mut app.primary()),
    }
}

pub(super) fn on_native_focus(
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
        FocusChange::Lost => surface_lost_focus(&mut surface),
    }
}

// The keys leave with the focus. A held button does not: the window that got
// the press still gets the moves and the release. `release_elsewhere` and the
// poll of the X server's pointer end a gesture whose release went to somebody
// else. The button's state has no say here: the button may be up already with
// its release still queued.
fn surface_lost_focus(surface: &mut SurfaceMut<'_, WgpuRenderer>) {
    if surface.has_active_primary_gesture() {
        surface.on_ime_preedit("", None);
    } else {
        cancel_surface_input(surface);
    }
}
