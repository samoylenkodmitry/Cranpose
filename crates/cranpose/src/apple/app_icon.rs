//! Shared Apple (iOS and macOS) application icon switching backend.
//!
//! - **iOS**: queries `CFBundleIcons -> CFBundleAlternateIcons` from the bundle
//!   `Info.plist` and switches via `UIApplication.setAlternateIconName`,
//!   publishing the updated icon name once the OS confirmation callback finishes.
//! - **macOS**: discovers alternate icons from `CFBundleIcons` and switches the
//!   Dock icon via `NSApplication.setApplicationIconImage`.

use std::sync::{Arc, Mutex};

use cranpose_services::{AppIconBackend, AppIconError, AppIconOutcome, set_platform_app_icon};
use dispatch2::DispatchQueue;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_foundation::{NSBundle, NSDictionary, NSString, ns_string};

fn alternate_icons_dictionary() -> Option<Retained<NSDictionary>> {
    let bundle = NSBundle::mainBundle();
    let icons_obj = bundle.objectForInfoDictionaryKey(ns_string!("CFBundleIcons"))?;
    let icons_dict = icons_obj.downcast::<NSDictionary>().ok()?;
    let alt_obj = icons_dict.objectForKey(ns_string!("CFBundleAlternateIcons"))?;
    alt_obj.downcast::<NSDictionary>().ok()
}

fn discover_bundle_alternate_icons() -> Vec<String> {
    let Some(alt_dict) = alternate_icons_dictionary() else {
        return Vec::new();
    };
    let keys = alt_dict.allKeys();
    let mut names = Vec::with_capacity(keys.count());
    for idx in 0..keys.count() {
        let key = keys.objectAtIndex(idx);
        if let Ok(name) = key.downcast::<NSString>() {
            let text = name.to_string();
            if !text.is_empty() {
                names.push(text);
            }
        }
    }
    names.sort();
    names
}

fn run_on_main_thread(task: impl FnOnce(MainThreadMarker) + Send + 'static) {
    if let Some(mtm) = MainThreadMarker::new() {
        task(mtm);
    } else {
        DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = MainThreadMarker::new() {
                task(mtm);
            }
        });
    }
}

struct AppleAppIcon {
    available: Vec<String>,
    active: Mutex<Option<String>>,
}

impl AppIconBackend for AppleAppIcon {
    fn supports_app_icon(&self) -> bool {
        platform::supports(&self.available)
    }

    fn active_icon(&self) -> Option<String> {
        platform::active(&self.active)
    }

    fn available_icons(&self) -> Vec<String> {
        self.available.clone()
    }

    fn set_icon(&self, icon: Option<&str>) -> Result<AppIconOutcome, AppIconError> {
        if !self.supports_app_icon() {
            return Err(AppIconError::Unsupported);
        }
        let target = platform::resolve_target(icon, &self.available)?;
        if platform::OUTCOME == AppIconOutcome::Applied
            && let Ok(mut guard) = self.active.lock()
        {
            (*guard).clone_from(&target);
        }
        run_on_main_thread(move |mtm| platform::apply(mtm, target.as_deref()));
        Ok(platform::OUTCOME)
    }
}

#[cfg(target_os = "ios")]
mod platform {
    use std::sync::Mutex;

    use block2::RcBlock;
    use cranpose_services::publish_app_icon_state;
    use objc2_foundation::NSError;
    use objc2_ui_kit::UIApplication;

    use super::{AppIconError, AppIconOutcome, MainThreadMarker, NSString};

    pub(super) const OUTCOME: AppIconOutcome = AppIconOutcome::PendingConfirmation;

    pub(super) fn supports(_available: &[String]) -> bool {
        MainThreadMarker::new()
            .is_none_or(|mtm| UIApplication::sharedApplication(mtm).supportsAlternateIcons())
    }

    pub(super) fn initial_active() -> Option<String> {
        MainThreadMarker::new().and_then(|mtm| {
            UIApplication::sharedApplication(mtm)
                .alternateIconName()
                .map(|name| name.to_string())
                .filter(|name| !name.is_empty())
        })
    }

    pub(super) fn active(cache: &Mutex<Option<String>>) -> Option<String> {
        if let Some(mtm) = MainThreadMarker::new() {
            let current = UIApplication::sharedApplication(mtm)
                .alternateIconName()
                .map(|name| name.to_string())
                .filter(|name| !name.is_empty());
            if let Ok(mut guard) = cache.lock() {
                (*guard).clone_from(&current);
            }
            return current;
        }
        cache.lock().ok().and_then(|guard| guard.clone())
    }

    pub(super) fn resolve_target(
        icon: Option<&str>,
        available: &[String],
    ) -> Result<Option<String>, AppIconError> {
        if let Some(name) = icon
            && !available.is_empty()
            && !available.iter().any(|known| known == name)
        {
            return Err(AppIconError::UnknownIcon(name.to_owned()));
        }
        Ok(icon.map(str::to_owned))
    }

    pub(super) fn apply(mtm: MainThreadMarker, target: Option<&str>) {
        let app = UIApplication::sharedApplication(mtm);
        let ns_name = target.map(NSString::from_str);
        let owned = target.map(str::to_owned);
        let completion = RcBlock::new(move |error: *mut NSError| {
            if error.is_null() {
                publish_app_icon_state(owned.clone());
            } else {
                log::warn!("cranpose: iOS alternate app icon switch returned an error");
            }
        });
        app.setAlternateIconName_completionHandler(ns_name.as_deref(), Some(&completion));
    }
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "NSApplication::setApplicationIconImage is marked unsafe in objc2-app-kit"
)]
mod platform {
    use std::sync::Mutex;

    use objc2::{AnyThread, rc::Retained};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSArray;

    use super::{
        AppIconError, AppIconOutcome, MainThreadMarker, NSBundle, NSDictionary, NSString,
        alternate_icons_dictionary, ns_string,
    };

    pub(super) const OUTCOME: AppIconOutcome = AppIconOutcome::Applied;

    pub(super) fn supports(available: &[String]) -> bool {
        !available.is_empty()
    }

    pub(super) fn initial_active() -> Option<String> {
        None
    }

    pub(super) fn active(cache: &Mutex<Option<String>>) -> Option<String> {
        cache.lock().ok().and_then(|guard| guard.clone())
    }

    pub(super) fn resolve_target(
        icon: Option<&str>,
        _available: &[String],
    ) -> Result<Option<String>, AppIconError> {
        match icon {
            None => Ok(None),
            Some(name) => {
                if load_macos_icon_image(name).is_none() {
                    return Err(AppIconError::UnknownIcon(name.to_owned()));
                }
                Ok(Some(name.to_owned()))
            }
        }
    }

    fn macos_icon_candidates(name: &str) -> Vec<String> {
        let mut candidates = vec![name.to_owned()];
        let Some(alt_dict) = alternate_icons_dictionary() else {
            return candidates;
        };
        let ns_key = NSString::from_str(name);
        let Some(entry_obj) = alt_dict.objectForKey(&ns_key) else {
            return candidates;
        };
        let Ok(entry_dict) = entry_obj.downcast::<NSDictionary>() else {
            return candidates;
        };
        if let Some(icon_name_obj) = entry_dict.objectForKey(ns_string!("CFBundleIconName"))
            && let Ok(icon_name) = icon_name_obj.downcast::<NSString>()
        {
            let text = icon_name.to_string();
            if !text.is_empty() && !candidates.contains(&text) {
                candidates.push(text);
            }
        }
        if let Some(files_obj) = entry_dict.objectForKey(ns_string!("CFBundleIconFiles"))
            && let Ok(files_arr) = files_obj.downcast::<NSArray>()
        {
            for idx in 0..files_arr.count() {
                if let Ok(file_name) = files_arr.objectAtIndex(idx).downcast::<NSString>() {
                    let text = file_name.to_string();
                    if !text.is_empty() && !candidates.contains(&text) {
                        candidates.push(text);
                    }
                }
            }
        }
        candidates
    }

    fn load_macos_icon_image(name: &str) -> Option<Retained<NSImage>> {
        let bundle = NSBundle::mainBundle();
        for candidate in macos_icon_candidates(name) {
            let ns_name = NSString::from_str(&candidate);
            if let Some(image) = NSImage::imageNamed(&ns_name) {
                return Some(image);
            }
            for ext in [ns_string!("icns"), ns_string!("png")] {
                if let Some(path) = bundle.pathForResource_ofType(Some(&ns_name), Some(ext))
                    && let Some(image) = NSImage::initWithContentsOfFile(NSImage::alloc(), &path)
                {
                    return Some(image);
                }
            }
        }
        None
    }

    pub(super) fn apply(mtm: MainThreadMarker, target: Option<&str>) {
        let app = NSApplication::sharedApplication(mtm);
        match target {
            None => {
                // SAFETY: called on the main thread (proven by `mtm`) to reset
                // the Dock icon to the bundle's primary application icon.
                unsafe { app.setApplicationIconImage(None) };
            }
            Some(icon_name) => {
                if let Some(image) = load_macos_icon_image(icon_name) {
                    // SAFETY: called on the main thread (proven by `mtm`) with
                    // a valid retained `NSImage` loaded from the main bundle.
                    unsafe { app.setApplicationIconImage(Some(&image)) };
                }
            }
        }
    }
}

pub(crate) fn register() {
    set_platform_app_icon(Arc::new(AppleAppIcon {
        available: discover_bundle_alternate_icons(),
        active: Mutex::new(platform::initial_active()),
    }));
}
