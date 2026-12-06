//! The platform backends of `cranpose_services` the desktop shell registers
//! before its event loop starts.

pub(super) fn register() {
    #[cfg(feature = "media-backend")]
    super::media::register();

    #[cfg(all(feature = "camera-desktop", target_os = "macos"))]
    crate::apple::camera::register();

    #[cfg(all(feature = "screen-capture-desktop", target_os = "macos"))]
    crate::apple::screen_capture::register();
    #[cfg(all(feature = "screen-capture-desktop", target_os = "linux"))]
    super::linux_screen_capture::register();
    #[cfg(all(feature = "screen-capture-desktop", target_os = "windows"))]
    super::windows_screen_capture::register();

    super::power::register();

    #[cfg(target_os = "macos")]
    crate::apple::network::register();
    #[cfg(target_os = "linux")]
    crate::linux_network::register();
    #[cfg(target_os = "windows")]
    super::windows_network::register();

    super::bundled_assets::register();
}
