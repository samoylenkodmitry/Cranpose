//! Desktop [`PlayerDisplayController`] wiring fullscreen and floating always-on-top
//! Picture-in-Picture transitions onto the primary winit window.

use std::sync::{Arc, Mutex, PoisonError};

use winit::{
    dpi::PhysicalSize,
    event_loop::EventLoopProxy,
    monitor::Fullscreen,
    window::{Window, WindowLevel as WinitWindowLevel},
};

use super::requested_size::requested_size;
use crate::{
    DisplayModeError, PlayerDisplayCapabilities, PlayerDisplayController, PlayerDisplayMode,
    clear_platform_player_display_controller, player_display_mode, publish_player_display_mode,
    set_platform_player_display_controller,
};

const PIP_LOGICAL_WIDTH: f32 = 400.0;
const PIP_LOGICAL_HEIGHT: f32 = 240.0;

#[derive(Default)]
struct DisplayShared {
    pending: Option<PlayerDisplayMode>,
}

struct DesktopPlayerDisplayController {
    shared: Arc<Mutex<DisplayShared>>,
    proxy: EventLoopProxy,
}

impl PlayerDisplayController for DesktopPlayerDisplayController {
    fn capabilities(&self) -> PlayerDisplayCapabilities {
        PlayerDisplayCapabilities {
            fullscreen: true,
            picture_in_picture: true,
        }
    }

    fn request_mode(&self, mode: PlayerDisplayMode) -> Result<(), DisplayModeError> {
        self.shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending = Some(mode);
        self.proxy.wake_up();
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct DesktopPlayerDisplay {
    window: Option<Arc<dyn Window>>,
    shared: Option<Arc<Mutex<DisplayShared>>>,
    applied: PlayerDisplayMode,
    saved_normal_size: Option<PhysicalSize<u32>>,
}

impl DesktopPlayerDisplay {
    pub(crate) fn register(&mut self, window: Arc<dyn Window>, proxy: EventLoopProxy) {
        let shared = Arc::new(Mutex::new(DisplayShared::default()));
        set_platform_player_display_controller(Arc::new(DesktopPlayerDisplayController {
            shared: Arc::clone(&shared),
            proxy,
        }));
        self.window = Some(window);
        self.shared = Some(shared);
        self.applied = PlayerDisplayMode::Normal;
        self.saved_normal_size = None;
    }

    pub(crate) fn unregister(&mut self) {
        if self.window.take().is_some() {
            self.shared = None;
            self.applied = PlayerDisplayMode::Normal;
            self.saved_normal_size = None;
            clear_platform_player_display_controller();
        }
    }

    pub(crate) fn about_to_wait(&mut self, scale_factor: f64) {
        let (Some(window), Some(shared)) = (&self.window, &self.shared) else {
            return;
        };
        let requested = shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending
            .take();
        if let Some(target) = requested {
            let current = window.surface_size();
            let transition = plan_transition(self.applied, target, current, self.saved_normal_size);
            self.saved_normal_size = transition.saved_normal_size;
            self.applied = target;
            apply_window_transition(window.as_ref(), transition, scale_factor);
            return;
        }
        // Reconcile OS-initiated exit from fullscreen (for example Escape or macOS window chrome).
        if self.applied == PlayerDisplayMode::Fullscreen
            && player_display_mode() == PlayerDisplayMode::Fullscreen
            && window.fullscreen().is_none()
        {
            self.applied = PlayerDisplayMode::Normal;
            if let Some(size) = self.saved_normal_size.take() {
                let _applied = window.request_surface_size(size.into());
            }
            publish_player_display_mode(PlayerDisplayMode::Normal);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DesktopWindowTransition {
    pub(crate) fullscreen: bool,
    pub(crate) always_on_top: bool,
    pub(crate) target_size: Option<TargetSize>,
    pub(crate) saved_normal_size: Option<PhysicalSize<u32>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetSize {
    Physical(PhysicalSize<u32>),
    PipLogical,
}

pub(crate) fn plan_transition(
    previous: PlayerDisplayMode,
    target: PlayerDisplayMode,
    current_size: PhysicalSize<u32>,
    saved_normal_size: Option<PhysicalSize<u32>>,
) -> DesktopWindowTransition {
    let saved = match (previous, target) {
        (
            PlayerDisplayMode::Normal,
            PlayerDisplayMode::Fullscreen | PlayerDisplayMode::PictureInPicture,
        ) => {
            if current_size.width > 0 && current_size.height > 0 {
                Some(current_size)
            } else {
                saved_normal_size
            }
        }
        (_, PlayerDisplayMode::Normal) => None,
        _ => saved_normal_size,
    };
    let target_size = match target {
        PlayerDisplayMode::Normal => saved_normal_size.map(TargetSize::Physical),
        PlayerDisplayMode::Fullscreen => None,
        PlayerDisplayMode::PictureInPicture => Some(TargetSize::PipLogical),
    };
    DesktopWindowTransition {
        fullscreen: target == PlayerDisplayMode::Fullscreen,
        always_on_top: target == PlayerDisplayMode::PictureInPicture,
        target_size,
        saved_normal_size: saved,
    }
}

fn apply_window_transition(
    window: &dyn Window,
    transition: DesktopWindowTransition,
    scale_factor: f64,
) {
    if transition.fullscreen {
        window.set_window_level(WinitWindowLevel::Normal);
        window.set_fullscreen(Some(Fullscreen::Borderless(None)));
    } else {
        window.set_fullscreen(None);
        window.set_window_level(if transition.always_on_top {
            WinitWindowLevel::AlwaysOnTop
        } else {
            WinitWindowLevel::Normal
        });
        match transition.target_size {
            Some(TargetSize::PipLogical) => {
                let _applied = window.request_surface_size(requested_size(
                    window,
                    PIP_LOGICAL_WIDTH,
                    PIP_LOGICAL_HEIGHT,
                    scale_factor,
                ));
            }
            Some(TargetSize::Physical(size)) => {
                let _applied = window.request_surface_size(size.into());
            }
            None => {}
        }
    }
}

#[cfg(test)]
#[path = "tests/player_display_tests.rs"]
mod tests;
