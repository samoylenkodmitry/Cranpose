//! The services that a page needs from its start. `cranpose-services` holds
//! the others and takes each one when an application first asks for it.

use std::{
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use cranpose_services::{
    AppBadgeBackend, Connectivity, DeviceInfo, DragAndDropBackend, DragAndDropCapabilities,
    Metering, NetworkMonitor, NetworkStatus, set_platform_app_badge, set_platform_device_info,
    set_platform_drag_and_drop, set_platform_network_monitor,
};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

pub(crate) fn register() {
    super::history::register();
    set_platform_device_info(Rc::new(WebDeviceInfo));
    #[cfg(feature = "video")]
    crate::install_player();
    super::power::register();
    super::clipboard::register_service();
    set_platform_drag_and_drop(Arc::new(WebDragAndDrop));
    set_platform_app_badge(Arc::new(WebAppBadge));
    super::passkeys::register();
    #[cfg(feature = "video")]
    register_player_display();
    register_network_monitor();
}

#[cfg(feature = "video")]
struct WebPlayerDisplayController;

#[cfg(feature = "video")]
fn web_document() -> Option<web_sys::Document> {
    web_sys::window().and_then(|window| window.document())
}

#[cfg(feature = "video")]
fn web_fullscreen_enabled() -> bool {
    web_document()
        .and_then(|doc| {
            js_sys::Reflect::get(doc.as_ref(), &JsValue::from_str("fullscreenEnabled")).ok()
        })
        .and_then(|val| val.as_bool())
        .unwrap_or(false)
}

#[cfg(feature = "video")]
fn web_is_fullscreen() -> bool {
    web_document()
        .and_then(|doc| {
            js_sys::Reflect::get(doc.as_ref(), &JsValue::from_str("fullscreenElement")).ok()
        })
        .is_some_and(|val| !val.is_null() && !val.is_undefined())
}

#[cfg(feature = "video")]
impl crate::PlayerDisplayController for WebPlayerDisplayController {
    fn capabilities(&self) -> crate::PlayerDisplayCapabilities {
        crate::PlayerDisplayCapabilities {
            fullscreen: web_fullscreen_enabled(),
            picture_in_picture: false,
        }
    }

    fn request_mode(&self, mode: crate::PlayerDisplayMode) -> Result<(), crate::DisplayModeError> {
        let Some(doc) = web_document() else {
            return Err(crate::DisplayModeError::Unsupported);
        };
        match mode {
            crate::PlayerDisplayMode::Fullscreen => {
                let Some(root) = doc.document_element() else {
                    return Err(crate::DisplayModeError::Unsupported);
                };
                let func =
                    js_sys::Reflect::get(root.as_ref(), &JsValue::from_str("requestFullscreen"))
                        .ok()
                        .and_then(|v| v.dyn_into::<js_sys::Function>().ok())
                        .ok_or(crate::DisplayModeError::Unsupported)?;
                let _ = func.call0(root.as_ref());
                Ok(())
            }
            crate::PlayerDisplayMode::Normal => {
                if web_is_fullscreen()
                    && let Ok(exit) =
                        js_sys::Reflect::get(doc.as_ref(), &JsValue::from_str("exitFullscreen"))
                    && let Ok(func) = exit.dyn_into::<js_sys::Function>()
                {
                    let _ = func.call0(doc.as_ref());
                }
                Ok(())
            }
            crate::PlayerDisplayMode::PictureInPicture => Err(crate::DisplayModeError::Unsupported),
        }
    }
}

#[cfg(feature = "video")]
fn register_player_display() {
    crate::set_platform_player_display_controller(Arc::new(WebPlayerDisplayController));
    let Some(doc) = web_document() else {
        return;
    };
    let closure = Closure::wrap(Box::new(|| {
        let mode = if web_is_fullscreen() {
            crate::PlayerDisplayMode::Fullscreen
        } else {
            crate::PlayerDisplayMode::Normal
        };
        crate::publish_player_display_mode(mode);
    }) as Box<dyn FnMut()>);
    let _ =
        doc.add_event_listener_with_callback("fullscreenchange", closure.as_ref().unchecked_ref());
    closure.forget();
}

struct WebAppBadge;

impl AppBadgeBackend for WebAppBadge {
    fn set_count(&self, count: u32) {
        let Some(navigator) = navigator() else {
            return;
        };
        if count == 0 {
            if let Ok(clear) =
                js_sys::Reflect::get(navigator.as_ref(), &JsValue::from_str("clearAppBadge"))
                && let Ok(func) = clear.dyn_into::<js_sys::Function>()
            {
                let _ = func.call0(navigator.as_ref());
            }
        } else if let Ok(set) =
            js_sys::Reflect::get(navigator.as_ref(), &JsValue::from_str("setAppBadge"))
            && let Ok(func) = set.dyn_into::<js_sys::Function>()
        {
            let _ = func.call1(navigator.as_ref(), &JsValue::from_f64(f64::from(count)));
        }
    }

    fn supports_badge(&self) -> bool {
        navigator()
            .and_then(|nav| {
                js_sys::Reflect::get(nav.as_ref(), &JsValue::from_str("setAppBadge")).ok()
            })
            .is_some_and(|val| val.is_function())
    }
}

struct WebDragAndDrop;

impl DragAndDropBackend for WebDragAndDrop {
    fn capabilities(&self) -> DragAndDropCapabilities {
        DragAndDropCapabilities {
            can_receive_drop: true,
            can_start_drag: false,
            reports_hover_position: true,
        }
    }
}

fn navigator() -> Option<web_sys::Navigator> {
    web_sys::window().map(|window| window.navigator())
}

struct WebDeviceInfo;

impl DeviceInfo for WebDeviceInfo {
    fn total_memory_bytes(&self) -> Option<u64> {
        let navigator = navigator()?;
        let value = js_sys::Reflect::get(navigator.as_ref(), &JsValue::from_str("deviceMemory"))
            .ok()?
            .as_f64()?;
        if value <= 0.0 {
            return None;
        }
        Some((value * 1024.0 * 1024.0 * 1024.0) as u64)
    }

    fn process_memory_limit_bytes(&self) -> Option<u64> {
        const WEB_PROCESS_LIMIT_CAP_BYTES: u64 = 1024 * 1024 * 1024;
        self.total_memory_bytes()
            .map(|bytes| bytes.min(WEB_PROCESS_LIMIT_CAP_BYTES))
    }
}

struct WebNetworkMonitor;

/// `navigator.onLine` observes connectivity. Browsers do not say whether a
/// connection is metered, so metering stays unknown.
impl NetworkMonitor for WebNetworkMonitor {
    fn status(&self) -> NetworkStatus {
        NetworkStatus {
            connectivity: if NETWORK_ONLINE.load(Ordering::Acquire) {
                Connectivity::Online
            } else {
                Connectivity::Offline
            },
            metering: Metering::Unknown,
        }
    }

    fn is_alive(&self) -> bool {
        web_sys::window().is_some()
    }

    fn reconnect(&self) {}
}

fn register_network_monitor() {
    let Some(window) = web_sys::window() else {
        return;
    };
    NETWORK_ONLINE.store(window.navigator().on_line(), Ordering::Release);
    for (event, value) in [("online", true), ("offline", false)] {
        let closure = Closure::wrap(Box::new(move || {
            NETWORK_ONLINE.store(value, Ordering::Release);
        }) as Box<dyn FnMut()>);
        let _ = window.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
        closure.forget();
    }
    set_platform_network_monitor(Arc::new(WebNetworkMonitor));
}

static NETWORK_ONLINE: AtomicBool = AtomicBool::new(true);
