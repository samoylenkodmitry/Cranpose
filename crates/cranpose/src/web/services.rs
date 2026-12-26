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
    Connectivity, DeviceInfo, DragAndDropBackend, DragAndDropCapabilities, Metering,
    NetworkMonitor, NetworkStatus, set_platform_device_info, set_platform_drag_and_drop,
    set_platform_network_monitor,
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
    register_network_monitor();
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
