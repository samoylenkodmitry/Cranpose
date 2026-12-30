//! What a page has for the services: its player, its motion sensor, its
//! notifications, its vibration and its share sheet. An accessor takes its
//! part when an application first asks for it, so a page whose application
//! never asks carries no code of it.

use std::cell::RefCell;

use crate::thread_state::LazySlot;

pub(crate) mod device_motion;
pub(crate) mod haptics;
pub(crate) mod location;
pub(crate) mod media;
pub mod media_element;
pub(crate) mod notifier;
pub(crate) mod passkeys;
pub(crate) mod share_sheet;
pub(crate) mod speech;

// What these parts keep between two calls, on the page's one thread.
pub(crate) struct PageState {
    pub(crate) media_browser: RefCell<Option<media::Browser>>,
    // `notifier::ActiveNotifications`
    pub(crate) active_notifications: LazySlot,
    pub(crate) device_motion: RefCell<Option<device_motion::Listener>>,
    pub(crate) location: RefCell<Option<location::Watcher>>,
    // `speech::ActiveSpeech`
    pub(crate) speech: LazySlot,
}

impl PageState {
    pub(crate) const fn new() -> Self {
        Self {
            media_browser: RefCell::new(None),
            active_notifications: LazySlot::new(),
            device_motion: RefCell::new(None),
            location: RefCell::new(None),
            speech: LazySlot::new(),
        }
    }
}

fn navigator() -> Option<web_sys::Navigator> {
    web_sys::window().map(|window| window.navigator())
}
