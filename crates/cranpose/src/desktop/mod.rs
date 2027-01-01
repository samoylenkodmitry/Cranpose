//! Desktop runtime for Compose applications.
//!
//! This module provides the desktop event loop implementation using winit.

pub(crate) mod accessibility;
pub(crate) mod accessibility_options;
pub(crate) mod apple_pool;
#[cfg(target_os = "linux")]
mod atspi;
pub(crate) mod bundled_assets;
#[cfg(feature = "screen-capture-desktop")]
pub(crate) mod capture_files;
pub(crate) mod clipboard;
pub(crate) mod cursor;
mod display_mode;
pub(crate) mod drag_and_drop;
pub(crate) mod event_loop;
mod event_loop_builder;
pub(crate) mod external_browsers;
mod frame_wake;
pub(crate) mod home_shortcut;
pub(crate) mod host_surface;
pub(crate) mod incoming;
pub(crate) mod input;
pub(crate) mod integration;
pub(crate) mod lifecycle;
#[cfg(target_os = "linux")]
mod linux_notifications;
#[cfg(all(feature = "screen-capture-desktop", target_os = "linux"))]
mod linux_screen_capture;
#[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
pub(crate) mod linux_text_menu;
#[cfg(target_os = "macos")]
mod macos_badge;
#[cfg(target_os = "macos")]
pub(crate) mod macos_clipboard;
#[cfg(target_os = "macos")]
pub(crate) mod macos_cursor;
#[cfg(target_os = "macos")]
pub(crate) mod macos_menu;
#[cfg(target_os = "macos")]
pub(crate) mod macos_open;
#[cfg(target_os = "macos")]
pub(crate) mod macos_power;
#[cfg(target_os = "macos")]
mod macos_presence;
#[cfg(target_os = "macos")]
pub(crate) mod macos_text_menu;
#[cfg(target_os = "macos")]
pub(crate) mod macos_window;
pub(crate) mod media_route;
#[cfg(all(
    feature = "desktop-menus",
    any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_arch = "wasm32"))
    )
))]
pub(crate) mod menus;
mod native_window_show;
mod platform_services;
#[cfg(feature = "video")]
mod player_display;
pub(crate) mod power;
mod requested_size;
pub(crate) mod screen_privacy;
mod screens;
pub(crate) mod text_edit_menu;
mod text_input;
#[cfg(all(
    feature = "screen-capture-desktop",
    any(target_os = "linux", target_os = "windows")
))]
mod threaded_capture;
mod window_level;
#[cfg(target_os = "windows")]
pub(crate) mod windows_cursor;
#[cfg(target_os = "windows")]
mod windows_links;
#[cfg(all(feature = "desktop-menus", target_os = "windows"))]
pub(crate) mod windows_menu;
#[cfg(target_os = "windows")]
pub(crate) mod windows_network;
#[cfg(target_os = "windows")]
pub(crate) mod windows_notifications;
#[cfg(all(feature = "screen-capture-desktop", target_os = "windows"))]
mod windows_screen_capture;
#[cfg(all(feature = "speech", target_os = "windows"))]
mod windows_speech;
#[cfg(target_os = "windows")]
pub(crate) mod windows_text_menu;
#[cfg(all(target_os = "linux", feature = "desktop-x11"))]
mod x11_compose_table;
mod x11_window_client;

pub use event_loop::*;

#[cfg(target_os = "macos")]
pub use crate::apple::notifier::{notification_link, notification_request};

#[cfg(feature = "media-backend")]
mod media;
#[cfg(all(
    feature = "media-backend",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
pub(crate) mod media_controls;

/// Changes how the running application shows itself. An
/// [`ApplicationPresence::Accessory`](crate::ApplicationPresence::Accessory)
/// application can show its Dock icon and menu bar while a settings window is
/// open, and hide them again when it closes. The application still ends by
/// the rule of the presence it was launched with. macOS only: Windows and
/// Linux give each window a task bar button already.
pub fn set_application_presence(presence: crate::ApplicationPresence) {
    #[cfg(target_os = "macos")]
    macos_presence::set(presence);
    #[cfg(not(target_os = "macos"))]
    let _ = presence;
}
