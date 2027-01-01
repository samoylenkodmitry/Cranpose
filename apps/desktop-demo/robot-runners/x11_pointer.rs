// A native motion event can land between a synthetic move and press.
// The X server orders both events when it owns the whole drag.
use cranpose::Robot;

use crate::text_showcase_external_helpers::{
    find_window_id, focused_x11_window_name, mouse_down_x11_button, mouse_up_x11_button,
    move_x11_mouse_in_window,
};

pub(crate) struct SystemPointer {
    window: String,
}

impl SystemPointer {
    pub(crate) fn over(window: &'static str) -> Self {
        Self {
            window: find_window_id(window),
        }
    }

    pub(crate) fn move_to(&mut self, _robot: &Robot, x: f32, y: f32) {
        move_x11_mouse_in_window(&self.window, x, y);
    }

    pub(crate) fn press(&mut self, _robot: &Robot) {
        mouse_down_x11_button("1");
    }

    pub(crate) fn release(&mut self, _robot: &Robot) {
        mouse_up_x11_button("1");
    }

    pub(crate) fn window_with_the_focus(&mut self) -> String {
        focused_x11_window_name()
    }
}
