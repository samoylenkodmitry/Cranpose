use std::sync::Arc;

use cranpose_services::{AppBadgeBackend, set_platform_app_badge};
use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use objc2_foundation::NSString;

struct MacosAppBadge;

impl AppBadgeBackend for MacosAppBadge {
    fn set_count(&self, count: u32) {
        if let Some(mtm) = MainThreadMarker::new() {
            apply_badge(mtm, count);
        } else {
            DispatchQueue::main().exec_async(move || {
                if let Some(mtm) = MainThreadMarker::new() {
                    apply_badge(mtm, count);
                }
            });
        }
    }
}

fn apply_badge(mtm: MainThreadMarker, count: u32) {
    let app = NSApplication::sharedApplication(mtm);
    let tile = app.dockTile();
    if count == 0 {
        tile.setBadgeLabel(None);
    } else {
        let label = NSString::from_str(&count.to_string());
        tile.setBadgeLabel(Some(&label));
    }
}

pub(crate) fn register() {
    set_platform_app_badge(Arc::new(MacosAppBadge));
}
