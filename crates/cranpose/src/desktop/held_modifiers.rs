// The modifier keys that are down, and what Control makes of a click.
//
// macOS opens a context menu on a click of the right button and on a click
// with Control held. AppKit tells of the second one as the left button, so
// the loop renames it before any part of it takes the click for a press of
// the primary pointer.

use winit::event::WindowEvent;
#[cfg(target_os = "macos")]
use winit::event::{ButtonSource, ElementState, MouseButton};

use super::App;
use crate::desktop::input::app_modifiers;

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the modifier keys in their module"
)]
impl App {
    // Takes the keys that `event` tells of, and gives the event on as the
    // app hears it.
    pub(super) fn heard_with_modifiers(&mut self, event: WindowEvent) -> WindowEvent {
        if let WindowEvent::ModifiersChanged(modifiers) = &event {
            self.current_modifiers = modifiers.state();
            if let Some(app) = &mut self.app {
                app.set_modifiers(app_modifiers(self.current_modifiers));
            }
        }
        #[cfg(target_os = "macos")]
        let event = self.context_click(event);
        event
    }

    // The release ends the click as the button that it began as, whichever
    // key is still down.
    #[cfg(target_os = "macos")]
    fn context_click(&mut self, mut event: WindowEvent) -> WindowEvent {
        if let WindowEvent::PointerButton { state, button, .. } = &mut event
            && matches!(button, ButtonSource::Mouse(MouseButton::Left))
        {
            let secondary = match state {
                ElementState::Pressed => {
                    self.control_click = self.current_modifiers.control_key();
                    self.control_click
                }
                ElementState::Released => std::mem::take(&mut self.control_click),
            };
            if secondary {
                *button = ButtonSource::Mouse(MouseButton::Right);
            }
        }
        event
    }
}
