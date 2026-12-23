// The release of the primary button that the pressed window does not get, as
// when a dialog of the platform took the pointer. The focus that leaves a
// window does not end its gesture, so the app has to learn in another way that
// the button is up. The X server answers a poll of the button. On the other
// platforms the raw events of the mouse tell of it, and a Wayland compositor
// takes the pointer from the window.

use std::time::{Duration, Instant};

use winit::{
    event::{ButtonId, DeviceEvent, ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, DeviceEvents},
};

use super::{App, native_surface, native_window_global_pointer_state};
use crate::winit_pointer::is_primary_pointer_button;

// How long the release of the window may take after the raw event of the
// mouse. Windows posts the raw event first, and winit may stop between the two
// to draw a frame. A gesture that ends this late does no harm; one that ends
// before its release arrives is lost.
const RELEASE_GRACE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Watch {
    // No window holds a press whose release may go elsewhere.
    #[default]
    Off,
    Held,
    // The button went up. The release that the window gets is due until then.
    ReleaseDue(Instant),
}

#[derive(Debug, Default)]
pub(super) struct ReleaseElsewhere {
    watch: Watch,
    raw: RawButtons,
}

impl ReleaseElsewhere {
    fn begin(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.watch = Watch::Held;
        self.raw.note_window_press();
        event_loop.listen_device_events(DeviceEvents::Always);
    }

    fn end(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.watch = Watch::Off;
        event_loop.listen_device_events(DeviceEvents::WhenFocused);
    }

    pub(super) fn on_device_event(&mut self, event: &DeviceEvent) {
        let DeviceEvent::Button { button, state } = *event else {
            return;
        };
        self.raw.change(button, state);
        if self.raw.are_up() {
            self.expect_release();
        }
    }

    fn expect_release(&mut self) {
        if self.watch == Watch::Held {
            self.watch = Watch::ReleaseDue(Instant::now() + RELEASE_GRACE);
        }
    }

    // When the event loop has to look again whether the release came.
    pub(super) fn deadline(&self) -> Option<Instant> {
        match self.watch {
            Watch::ReleaseDue(deadline) => Some(deadline),
            Watch::Off | Watch::Held => None,
        }
    }
}

// The mouse buttons of the desktop, whichever window has them. The platform
// may have swapped the left and the right one for the windows, so nothing
// here says which of them is the primary one.
#[derive(Debug, Default)]
struct RawButtons {
    down: u32,
    // A window got a press that no raw event told of, as when the click also
    // gave the app the focus.
    unseen_press: bool,
}

impl RawButtons {
    fn note_window_press(&mut self) {
        self.unseen_press = self.down == 0;
    }

    fn change(&mut self, button: ButtonId, state: ElementState) {
        let bit = 1_u32.checked_shl(button).unwrap_or_default();
        match state {
            ElementState::Pressed => self.down |= bit,
            ElementState::Released if self.down & bit == 0 => self.unseen_press = false,
            ElementState::Released => self.down &= !bit,
        }
    }

    fn are_up(&self) -> bool {
        self.down == 0 && !self.unseen_press
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "a release that goes elsewhere in its module"
)]
impl App {
    pub(super) fn watch_for_a_release_elsewhere(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        event: &WindowEvent,
    ) {
        match event {
            WindowEvent::PointerButton {
                state: ElementState::Pressed,
                button,
                ..
            } if is_primary_pointer_button(button)
                && native_window_global_pointer_state(&self.native_window_platform_probe)
                    .is_none() =>
            {
                self.release_elsewhere.begin(event_loop);
            }
            // The app hears nothing more of the buttons that are still down.
            WindowEvent::Focused(false) if self.release_elsewhere.watch == Watch::Off => {
                self.release_elsewhere.raw = RawButtons::default();
            }
            event if compositor_took_the_pointer(event_loop, event) => {
                self.release_elsewhere.expect_release();
            }
            _ => {}
        }
    }

    // Cancels the gesture and the window drag whose release went elsewhere.
    pub(super) fn cancel_press_released_elsewhere(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        now: Instant,
    ) -> bool {
        if self.release_elsewhere.watch == Watch::Off {
            return false;
        }
        let Some(mut app) = self.app.take() else {
            return false;
        };
        let held = app.has_active_primary_gesture()
            || self.native_windows.values().any(|native| {
                native.active_drag.is_some()
                    || native_surface(&mut app, native)
                        .is_some_and(|surface| surface.has_active_primary_gesture())
            });
        let lost = held
            && self
                .release_elsewhere
                .deadline()
                .is_some_and(|deadline| deadline <= now);
        if lost {
            log::debug!(target: "cranpose::input", "the release of a held press went elsewhere");
            self.native_windows
                .values_mut()
                .for_each(|native| native.active_drag = None);
            self.cancel_held_press(&mut app, None);
        }
        if lost || !held {
            self.release_elsewhere.end(event_loop);
        }
        self.app = Some(app);
        lost
    }
}

// Whether the pressed window lost the pointer. A Wayland compositor leaves it
// with that window until the release, unless it takes the press for itself.
#[cfg(all(target_os = "linux", feature = "desktop-wayland"))]
fn compositor_took_the_pointer(event_loop: &dyn ActiveEventLoop, event: &WindowEvent) -> bool {
    use winit::{event::PointerKind, platform::wayland::ActiveEventLoopExtWayland};

    matches!(
        event,
        WindowEvent::PointerLeft {
            kind: PointerKind::Mouse,
            ..
        }
    ) && event_loop.is_wayland()
}

#[cfg(not(all(target_os = "linux", feature = "desktop-wayland")))]
fn compositor_took_the_pointer(_event_loop: &dyn ActiveEventLoop, _event: &WindowEvent) -> bool {
    false
}

#[cfg(test)]
#[path = "tests/release_elsewhere_tests.rs"]
mod tests;
