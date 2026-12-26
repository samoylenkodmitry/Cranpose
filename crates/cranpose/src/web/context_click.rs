//! The click that opens a context menu on a Mac: a press with Control held.
//! Chrome and Safari tell of it as the left button. Firefox tells of it as the
//! right one.

use std::cell::Cell;

use web_sys::MouseEvent;

const PRIMARY: u16 = 1;
const SECONDARY: u16 = 2;

pub(super) fn is_apple_host(window: &web_sys::Window) -> bool {
    let navigator = window.navigator();
    let matches_apple = |value: &str| {
        value.contains("Mac")
            || value.contains("iPhone")
            || value.contains("iPad")
            || value.contains("iPod")
    };
    navigator
        .platform()
        .ok()
        .is_some_and(|platform| matches_apple(&platform))
        || navigator
            .user_agent()
            .ok()
            .is_some_and(|ua| matches_apple(&ua))
}

pub(super) struct ContextClick {
    on_a_mac: bool,
    held: Cell<bool>,
}

impl ContextClick {
    pub(super) fn new() -> Self {
        let platform = web_sys::window().and_then(|window| window.navigator().platform().ok());
        Self {
            on_a_mac: platform.is_some_and(|platform| platform.starts_with("Mac")),
            held: Cell::new(false),
        }
    }

    // The buttons that `event` holds as the app hears them, after it heard
    // `before`. The release ends the click as the button that it began as,
    // whichever key is still down.
    pub(super) fn buttons_after(&self, before: u16, event: &MouseEvent) -> u16 {
        let buttons = event.buttons();
        if buttons & PRIMARY == 0 {
            self.held.set(false);
        } else if before & PRIMARY == 0 && self.on_a_mac && event.ctrl_key() {
            self.held.set(true);
        }
        if self.held.get() {
            buttons & !PRIMARY | SECONDARY
        } else {
            buttons
        }
    }
}
