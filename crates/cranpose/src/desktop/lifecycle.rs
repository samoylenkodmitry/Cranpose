use cranpose_services::{LifecycleState, window_lifecycle_state};
use winit::{event::WindowEvent, window::WindowId};

pub(crate) struct WindowPresence {
    primary: WindowId,
    focused: Vec<WindowId>,
    occluded: bool,
    minimized: bool,
    published: LifecycleState,
}

impl WindowPresence {
    pub(crate) fn shown(primary: WindowId) -> Self {
        Self {
            primary,
            focused: vec![primary],
            occluded: false,
            minimized: false,
            published: LifecycleState::Resumed,
        }
    }

    // Follows `event` of `window`. True when it shows the primary window
    // again after it was hidden.
    pub(crate) fn observe(&mut self, window: WindowId, event: &WindowEvent) -> bool {
        let primary = window == self.primary;
        match event {
            WindowEvent::Focused(true) if !self.focused.contains(&window) => {
                self.focused.push(window);
            }
            WindowEvent::Focused(false) | WindowEvent::Destroyed => {
                self.focused.retain(|focused| *focused != window);
            }
            WindowEvent::SurfaceResized(size) if primary => {
                self.minimized = size.width == 0 || size.height == 0;
            }
            _ => {}
        }
        primary && shown_again(&mut self.occluded, event)
    }

    pub(crate) fn settled(&mut self) -> Option<LifecycleState> {
        let visible = self.presentable();
        let state = window_lifecycle_state(visible, !self.focused.is_empty());
        if state == self.published {
            return None;
        }
        self.published = state;
        Some(state)
    }

    pub(crate) fn presentable(&self) -> bool {
        !self.occluded && !self.minimized
    }
}

// Follows in `occluded` whether `event` hides its window. True when it shows
// the window again after it was hidden: the system may have dropped its
// pictures meanwhile. A window that shows for the first time dropped none.
pub(crate) fn shown_again(occluded: &mut bool, event: &WindowEvent) -> bool {
    let WindowEvent::Occluded(now) = event else {
        return false;
    };
    std::mem::replace(occluded, *now) && !*now
}

#[cfg(test)]
#[path = "tests/lifecycle.rs"]
mod tests;
