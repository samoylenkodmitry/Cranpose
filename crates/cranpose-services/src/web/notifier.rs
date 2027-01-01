use cranpose_core::collections::map::HashMap;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

use crate::{
    notifier::{Notifier, NotifyRequest},
    opened_links::publish_opened_link,
};

pub(crate) struct WebNotifier;

// Each shown notification under the id of its request, with the closure that its click calls.
type ActiveNotifications = HashMap<String, (web_sys::Notification, Closure<dyn FnMut()>)>;

fn with_active<R>(f: impl FnOnce(&mut ActiveNotifications) -> R) -> R {
    crate::thread_state::with(|state| state.page.active_notifications.with_mut(f))
}

impl Notifier for WebNotifier {
    // A page in Safari on an iPhone and one in a web view have no
    // notifications, and there each use of the class throws.
    fn supported(&self) -> bool {
        js_sys::Reflect::has(&js_sys::global(), &JsValue::from_str("Notification")).unwrap_or(false)
    }

    fn request_permission(&self) {
        if self.supported()
            && let Ok(answer) = web_sys::Notification::request_permission()
        {
            wasm_bindgen_futures::spawn_local(async move {
                let _ = wasm_bindgen_futures::JsFuture::from(answer).await;
                crate::publish_notification_permission();
            });
        }
    }

    fn allowed(&self) -> bool {
        self.supported()
            && web_sys::Notification::permission() == web_sys::NotificationPermission::Granted
    }

    fn notify(&self, request: NotifyRequest) {
        if !self.allowed() {
            log::debug!("web notification dropped (permission not granted)");
            return;
        }
        let options = web_sys::NotificationOptions::new();
        options.set_body(&request.body);
        options.set_tag(&request.id);
        if request.sound == crate::NotificationSound::Silent {
            options.set_silent(Some(true));
        }
        options.set_require_interaction(request.ongoing);
        let Ok(notification) = web_sys::Notification::new_with_options(&request.title, &options)
        else {
            log::warn!("failed to post web notification");
            return;
        };

        let deeplink = request.deeplink.clone();
        let on_click = Closure::wrap(Box::new(move || {
            if let Some(link) = &deeplink {
                publish_opened_link(link.clone());
            }
            if let Some(window) = web_sys::window() {
                let _ = window.focus();
            }
        }) as Box<dyn FnMut()>);
        notification.set_onclick(Some(on_click.as_ref().unchecked_ref()));

        let previous =
            with_active(|active| active.insert(request.id.clone(), (notification, on_click)));
        if let Some((previous, _closure)) = previous {
            previous.close();
        }
    }

    fn cancel(&self, id: &str) {
        if let Some((notification, _closure)) = with_active(|active| active.remove(id)) {
            notification.close();
        }
    }
}
