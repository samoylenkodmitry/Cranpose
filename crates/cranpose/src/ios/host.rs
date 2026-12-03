use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
};

use cranpose_services::{
    HostController, PlatformDirectories, SystemBarIcons, set_application_id, set_host_controller,
    system_bar_icons,
};
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_foundation::NSBundle;
use objc2_ui_kit::UIApplication;
use winit::{
    platform::ios::{StatusBarStyle, WindowExtIOS},
    window::Window,
};

const ICONS_UNSET: u8 = 0;
const ICONS_FOLLOW_SYSTEM: u8 = 1;
const ICONS_DARK: u8 = 2;
const ICONS_LIGHT: u8 = 3;

static REQUESTED_SYSTEM_BAR_ICONS: AtomicU8 = AtomicU8::new(ICONS_UNSET);
static REQUESTED_KEEP_SCREEN_ON: AtomicBool = AtomicBool::new(false);

fn encode_system_bar_icons(icons: SystemBarIcons) -> u8 {
    match icons {
        SystemBarIcons::FollowSystem => ICONS_FOLLOW_SYSTEM,
        SystemBarIcons::Dark => ICONS_DARK,
        SystemBarIcons::Light => ICONS_LIGHT,
    }
}

fn requested_system_bar_icons() -> SystemBarIcons {
    match REQUESTED_SYSTEM_BAR_ICONS.load(Ordering::Acquire) {
        ICONS_FOLLOW_SYSTEM => SystemBarIcons::FollowSystem,
        ICONS_DARK => SystemBarIcons::Dark,
        ICONS_LIGHT => SystemBarIcons::Light,
        _ => system_bar_icons(),
    }
}

fn apply_keep_screen_on() {
    if let Some(mtm) = MainThreadMarker::new() {
        UIApplication::sharedApplication(mtm)
            .setIdleTimerDisabled(REQUESTED_KEEP_SCREEN_ON.load(Ordering::Acquire));
    }
}

struct IosHost;

impl HostController for IosHost {
    fn set_keep_screen_on(&self, enabled: bool) {
        REQUESTED_KEEP_SCREEN_ON.store(enabled, Ordering::Release);
        if MainThreadMarker::new().is_some() {
            apply_keep_screen_on();
        } else {
            DispatchQueue::main().exec_async(apply_keep_screen_on);
        }
    }

    fn set_system_bar_icons(&self, icons: SystemBarIcons) {
        REQUESTED_SYSTEM_BAR_ICONS.store(encode_system_bar_icons(icons), Ordering::Release);
        if MainThreadMarker::new().is_some() {
            refresh_system_bar_icons();
        } else {
            DispatchQueue::main().exec_async(refresh_system_bar_icons);
        }
    }

    fn platform_directories(&self) -> Option<PlatformDirectories> {
        Some(crate::apple::mobile::sandbox_directories())
    }

    fn exit(&self) {}

    fn background(&self) {}

    fn durable_save_deadline(&self) -> std::time::Duration {
        std::time::Duration::from_secs(5)
    }
}

fn show_system_bar_icons(window: &dyn Window, icons: SystemBarIcons) {
    window.set_preferred_status_bar_style(match icons {
        SystemBarIcons::FollowSystem => StatusBarStyle::Default,
        SystemBarIcons::Dark => StatusBarStyle::DarkContent,
        SystemBarIcons::Light => StatusBarStyle::LightContent,
    });
}

// Reapplies the latest requested status bar style on the main thread, after
// either a new request or the window attaching to its UIWindowScene.
pub(crate) fn refresh_system_bar_icons() {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let icons = requested_system_bar_icons();
    let window = crate::thread_state::with(|state| state.ios.winit_window.borrow().clone());
    if let Some(window) = window {
        show_system_bar_icons(window.as_ref(), icons);
    }
}

// Keeps the app's window, which shows the system bar icons asked for so far.
pub(crate) fn hold_window(window: Arc<dyn Window>) {
    crate::thread_state::with(|state| *state.ios.winit_window.borrow_mut() = Some(window));
    refresh_system_bar_icons();
}

fn bundle_identifier() -> Option<String> {
    let bundle = NSBundle::mainBundle();
    bundle
        .bundleIdentifier()
        .map(|identifier| identifier.to_string())
}

pub(crate) fn register() {
    if let Some(identifier) = bundle_identifier()
        && let Err(error) = set_application_id(&identifier)
    {
        log::warn!("cranpose: the iOS bundle identifier is not a usable application id: {error}");
    }
    set_host_controller(Arc::new(IosHost));
    crate::pipeline_cache_file::publish();
    #[cfg(feature = "video")]
    crate::install_player();
}
