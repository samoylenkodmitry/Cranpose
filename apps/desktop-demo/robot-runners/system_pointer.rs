// The pointer that a robot presses with where a drag has to outlive a change
// of the active window. `windows_pointer.rs` has the system's own one. macOS
// lets only an app that the user trusts move its pointer, so the robot's own
// events stand in for it here.

use cranpose::Robot;

pub(crate) struct SystemPointer;

impl SystemPointer {
    pub(crate) fn over(_window: &'static str) -> Self {
        Self
    }

    pub(crate) fn move_to(&mut self, robot: &Robot, x: f32, y: f32) {
        robot.mouse_move(x, y).expect("the pointer moves");
    }

    pub(crate) fn press(&mut self, robot: &Robot) {
        robot.mouse_down().expect("the button goes down");
    }

    pub(crate) fn release(&mut self, robot: &Robot) {
        robot.mouse_up().expect("the button goes up");
    }

    // The title of the window that gets the keys.
    pub(crate) fn window_with_the_focus(&mut self) -> String {
        window_with_the_focus()
    }
}

#[cfg(target_os = "macos")]
fn window_with_the_focus() -> String {
    dispatch2::run_on_main(|main_thread| {
        objc2_app_kit::NSApplication::sharedApplication(main_thread)
            .keyWindow()
            .map(|window| window.title().to_string())
            .unwrap_or_default()
    })
}

#[cfg(not(target_os = "macos"))]
fn window_with_the_focus() -> String {
    crate::text_showcase_external_helpers::focused_x11_window_name()
}
