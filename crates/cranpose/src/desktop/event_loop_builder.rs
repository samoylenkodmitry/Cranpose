//! The winit event loop each desktop platform runs on.

use winit::event_loop::EventLoop;

use crate::ApplicationPresence;

#[cfg_attr(
    not(target_os = "macos"),
    expect(unused_variables, reason = "only macOS has a Dock icon to leave out")
)]
pub(crate) fn build_event_loop(
    presence: ApplicationPresence,
) -> Result<EventLoop, winit::error::EventLoopError> {
    #[cfg(all(target_os = "linux", feature = "desktop-x11"))]
    if std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty()) {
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
