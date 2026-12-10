#![expect(unsafe_code, reason = "Objective-C observer for UIKit memory warnings")]

use std::sync::{Arc, OnceLock};

use cranpose_services::{
    HostController, MemoryPressure, PlatformDirectories, SystemBarIcons, publish_memory_pressure,
    set_application_id, set_host_controller, system_bar_icons,
};
use dispatch2::DispatchQueue;
use objc2::{AnyThread, MainThreadMarker, define_class, msg_send, rc::Retained, sel};
use objc2_foundation::{
    NSBundle, NSNotification, NSNotificationCenter, NSNotificationName, NSObject, NSObjectProtocol,
};
use objc2_ui_kit::{UIApplication, UIApplicationDidReceiveMemoryWarningNotification};
use winit::{
    platform::ios::{StatusBarStyle, WindowExtIOS},
    window::Window,
};

struct IosHost;

impl HostController for IosHost {
    fn set_keep_screen_on(&self, enabled: bool) {
        if let Some(mtm) = MainThreadMarker::new() {
            UIApplication::sharedApplication(mtm).setIdleTimerDisabled(enabled);
        } else {
            DispatchQueue::main().exec_async(move || {
                if let Some(mtm) = MainThreadMarker::new() {
                    UIApplication::sharedApplication(mtm).setIdleTimerDisabled(enabled);
                }
            });
        }
    }

    fn set_system_bar_icons(&self, icons: SystemBarIcons) {
        if MainThreadMarker::new().is_some() {
            apply_system_bar_icons(icons);
        } else {
            DispatchQueue::main().exec_async(move || apply_system_bar_icons(icons));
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

fn apply_system_bar_icons(icons: SystemBarIcons) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let window = crate::thread_state::with(|state| state.ios.winit_window.borrow().clone());
    if let Some(window) = window {
        show_system_bar_icons(window.as_ref(), icons);
    }
}

// Reapplies the current requested status bar style on the main thread, after
// the window attaches to its UIWindowScene.
pub(crate) fn refresh_system_bar_icons() {
    apply_system_bar_icons(system_bar_icons());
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

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = AnyThread]
    #[name = "CranposeMemoryWarningObserver"]
    #[ivars = ()]
    struct MemoryWarningObserver;

    unsafe impl NSObjectProtocol for MemoryWarningObserver {}

    impl MemoryWarningObserver {
        #[unsafe(method(didReceiveMemoryWarning:))]
        fn did_receive_memory_warning(&self, _notification: &NSNotification) {
            publish_memory_pressure(MemoryPressure::Critical);
        }
    }
);

struct SendObserver {
    _observer: Retained<MemoryWarningObserver>,
}

// SAFETY: This observer holds no ivars under `AnyThread`. Its selector only
// invokes thread-safe `publish_memory_pressure`.
unsafe impl Send for SendObserver {}
// SAFETY: Shared references never mutate state inside this observer.
unsafe impl Sync for SendObserver {}

fn memory_warning_notification_name() -> &'static NSNotificationName {
    // SAFETY: UIKit exposes this notification name as an immutable global.
    unsafe { UIApplicationDidReceiveMemoryWarningNotification }
}

// Registers one process-wide observer for UIKit memory warnings.
fn register_memory_warning_observer() {
    static OBSERVER: OnceLock<SendObserver> = OnceLock::new();
    let _: &SendObserver = OBSERVER.get_or_init(|| {
        let allocated = MemoryWarningObserver::alloc().set_ivars(());
        // SAFETY: The observer inherits directly from `NSObject` with empty
        // ivars. Sending `init` returns a valid instance.
        let observer: Retained<MemoryWarningObserver> =
            unsafe { msg_send![super(allocated), init] };
        let center = NSNotificationCenter::defaultCenter();
        let name = memory_warning_notification_name();
        // SAFETY: `OBSERVER` retains `observer` for the full process lifetime.
        unsafe {
            center.addObserver_selector_name_object(
                &observer,
                sel!(didReceiveMemoryWarning:),
                Some(name),
                None,
            );
        }
        SendObserver {
            _observer: observer,
        }
    });
}

pub(crate) fn register() {
    if let Some(identifier) = bundle_identifier()
        && let Err(error) = set_application_id(&identifier)
    {
        log::warn!("cranpose: the iOS bundle identifier is not a usable application id: {error}");
    }
    set_host_controller(Arc::new(IosHost));
    register_memory_warning_observer();
    crate::pipeline_cache_file::publish();
    #[cfg(feature = "video")]
    crate::install_player();
}

#[cfg(test)]
fn post_memory_warning_notification() {
    let center = NSNotificationCenter::defaultCenter();
    let name = memory_warning_notification_name();
    // SAFETY: Posting UIKit's memory warning with no sender passes only a
    // static notification name to the process notification center.
    unsafe { center.postNotificationName_object(name, None) };
}

#[cfg(test)]
#[path = "tests/memory_pressure_tests.rs"]
mod tests;
