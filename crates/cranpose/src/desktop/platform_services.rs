//! The platform backends of `cranpose_services` the desktop shell registers
//! before its event loop starts.

use crate::app_launcher::AppSettings;

pub(super) fn register(settings: &AppSettings) {
    let capabilities = &settings.capabilities;
    // macOS takes the declared services; Linux and Windows go by the features.
    if cfg!(target_os = "macos") {
        capabilities.start(crate::capabilities::LAUNCH);
    }

    #[cfg(feature = "media-backend")]
    super::media::register();

    #[cfg(all(feature = "screen-capture-desktop", target_os = "linux"))]
    super::linux_screen_capture::register();
    #[cfg(all(feature = "screen-capture-desktop", target_os = "windows"))]
    super::windows_screen_capture::register();
    #[cfg(all(feature = "speech", target_os = "windows"))]
    super::windows_speech::register();

    #[cfg(target_os = "linux")]
    super::linux_notifications::register();
    #[cfg(target_os = "macos")]
    crate::apple::notifier::register();

    super::power::register();

    #[cfg(target_os = "macos")]
    crate::apple::network::register();
    // On Linux, `linux_network::register()` runs after Frame 0 in `post_frame0`.
    #[cfg(target_os = "windows")]
    super::windows_network::register();
    #[cfg(target_os = "windows")]
    super::windows_notifications::register();
    #[cfg(target_os = "windows")]
    super::windows_links::register(settings);

    #[cfg(target_os = "macos")]
    super::macos_badge::register();
    #[cfg(all(target_os = "macos", feature = "renderer-wgpu"))]
    crate::apple::app_icon::register();

    super::bundled_assets::register();
    super::clipboard::register();
    super::external_browsers::register();
    super::home_shortcut::register();
    super::media_route::register();
}
