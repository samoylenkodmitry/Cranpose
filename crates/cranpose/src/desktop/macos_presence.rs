use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

use crate::ApplicationPresence;

pub(crate) fn set(presence: ApplicationPresence) {
    let Some(mtm) = MainThreadMarker::new() else {
        log::warn!("cranpose: the application presence changes on the main thread only");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let policy = match presence {
        ApplicationPresence::Regular => NSApplicationActivationPolicy::Regular,
        ApplicationPresence::Accessory => NSApplicationActivationPolicy::Accessory,
    };
    if !app.setActivationPolicy(policy) {
        log::warn!("cranpose: macOS kept the application presence");
        return;
    }
    if presence == ApplicationPresence::Regular {
        app.activate();
    }
}
