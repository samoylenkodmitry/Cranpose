//! What a page has for the services: its player, its motion sensor, its
//! notifications, its vibration and its share sheet. An accessor takes its
//! part when an application first asks for it, so a page whose application
//! never asks carries no code of it.

use std::cell::RefCell;

use cranpose_core::collections::map::HashMap;

pub(crate) mod device_motion;
pub(crate) mod haptics;
pub(crate) mod media;
pub mod media_element;
pub(crate) mod notifier;
pub(crate) mod share_sheet;

// What these parts keep between two calls, on the page's one thread.
#[derive(Default)]
pub(crate) struct PageState {
    pub(crate) media_browser: RefCell<Option<media::Browser>>,
    pub(crate) active_notifications: RefCell<HashMap<String, notifier::ActiveNotification>>,
    pub(crate) device_motion: RefCell<Option<device_motion::Listener>>,
}

fn navigator() -> Option<web_sys::Navigator> {
    web_sys::window().map(|window| window.navigator())
}
