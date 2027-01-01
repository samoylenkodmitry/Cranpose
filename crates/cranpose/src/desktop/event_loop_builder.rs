//! The winit event loop each desktop platform runs on.

use winit::event_loop::EventLoop;

use super::accessibility_options::OptionsSource;
use crate::ApplicationPresence;

#[cfg(all(target_os = "linux", feature = "desktop-x11"))]
fn names_x_display() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty())
}

// Names the application, and sets what the event loop needs of a process that
// has not started a thread yet. The folders of the application follow its id.
pub(crate) fn prepare_process(application_id: Option<&str>) {
    crate::application_id::register(application_id);
    #[cfg(all(target_os = "linux", feature = "desktop-x11"))]
    if names_x_display() {
        super::x11_compose_table::keep();
    }
}

#[cfg_attr(
    not(target_os = "macos"),
    expect(unused_variables, reason = "only macOS has a Dock icon to leave out")
)]
pub(crate) fn build_event_loop(
    presence: ApplicationPresence,
) -> Result<EventLoop, winit::error::EventLoopError> {
    #[cfg(all(target_os = "linux", feature = "desktop-x11"))]
    if names_x_display() {
        use winit::platform::x11::EventLoopBuilderExtX11;

        match EventLoop::builder().with_x11().build() {
            Ok(event_loop) => return Ok(event_loop),
            Err(error) => log::warn!("cranpose: the X display is unavailable: {error}"),
        }
    }
    // winit's menu is installed after the first frame (`macos_menu`).
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        let policy = match presence {
            ApplicationPresence::Regular => ActivationPolicy::Regular,
            ApplicationPresence::Accessory => ActivationPolicy::Accessory,
        };
        EventLoop::builder()
            .with_activation_policy(policy)
            .with_default_menu(false)
            .build()
    }
    #[cfg(all(target_os = "windows", feature = "desktop-menus"))]
    {
        use winit::platform::windows::EventLoopBuilderExtWindows;
        EventLoop::builder()
            .with_msg_hook(super::windows_menu::translate_shortcut)
            .build()
    }
    #[cfg(not(any(
        target_os = "macos",
        all(target_os = "windows", feature = "desktop-menus")
    )))]
    EventLoop::builder().build()
}

// An X11 window's scale is the DPI of the desktop's settings daemon. The daemon
// multiplies that DPI by the text scale, if the desktop has one.
#[cfg_attr(
    not(all(target_os = "linux", feature = "desktop-x11")),
    expect(unused_variables, reason = "only X11 puts the text scale into the DPI")
)]
pub(crate) fn options_source(event_loop: &EventLoop) -> OptionsSource {
    #[cfg(all(target_os = "linux", feature = "desktop-x11"))]
    if winit::platform::x11::EventLoopExtX11::is_x11(event_loop) {
        return OptionsSource::SystemWithoutTextScale;
    }
    OptionsSource::System
}
