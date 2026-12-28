// What the platform's pointer shows beside the events: a press or a release of
// the primary button that no event told of.

use std::time::Instant;

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;
use winit::{
    dpi::PhysicalPosition, event_loop::ActiveEventLoop, window::WindowId as WinitWindowId,
};

use super::{
    App, NativeWindowPointerState, apply_primary_pointer_button_frame_request, input_frame_request,
    native_window_global_pointer_state, native_window_local_pointer_physical,
    native_window_surface_contains_pointer, request_redraw_once, unreported_button::ButtonChange,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PrimaryPointerGesturePollAction {
    Inactive,
    Pressed(NativeWindowPointerState),
    ReleaseAt(PhysicalPosition<f64>),
}

// What a poll that finds `pointer` does to an active gesture that no robot
// drives.
pub(super) fn primary_pointer_gesture_poll_action(
    pointer: Option<NativeWindowPointerState>,
) -> PrimaryPointerGesturePollAction {
    match pointer {
        Some(pointer) if pointer.primary_down => PrimaryPointerGesturePollAction::Pressed(pointer),
        Some(pointer) => PrimaryPointerGesturePollAction::ReleaseAt(pointer.position),
        None => PrimaryPointerGesturePollAction::Inactive,
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "what the platform's pointer shows beside the events, in its module"
)]
impl App {
    // Reads what the platform's pointer shows beside the events. Returns
    // whether the event loop has to look at it again before it waits.
    pub(super) fn poll_pointer(&mut self, event_loop: &dyn ActiveEventLoop, now: Instant) -> bool {
        let looks = self.looks_at_the_pointer(now);
        self.unreported_button.begin_turn();
        let found =
            looks && (self.poll_native_primary_release() | self.poll_missed_primary_press());
        if found | self.cancel_press_released_elsewhere(event_loop, now) {
            self.refresh_and_sync_native_windows(event_loop);
        }
        if self.poll_active_native_window_drags(now) {
            self.refresh_and_sync_native_windows(event_loop);
        }
        let turn_again = looks && self.poll_primary_pointer_gesture()
            || self.unreported_button.awaits_an_event();
        if self.poll_external_native_window_moves(now) {
            self.refresh_and_sync_native_windows(event_loop);
        }
        turn_again
    }

    // When the loop has to look at the pointer again with no event to wake it.
    pub(super) fn pointer_deadline(&self) -> Option<Instant> {
        self.release_elsewhere
            .deadline()
            .into_iter()
            .chain(self.pointer_looks.deadline())
            .min()
    }

    // Whether this turn asks for the platform's pointer, which only a held
    // button or a move over a window makes worth a look.
    fn looks_at_the_pointer(&mut self, now: Instant) -> bool {
        if !self.native_window_platform_probe.answers_after_a_wait() {
            return true;
        }
        let watches = self.native_global_primary_down
            || self.pointer_moved_in.is_some()
            || self
                .app
                .as_ref()
                .is_some_and(AppShell::has_active_primary_gesture);
        if !watches {
            self.pointer_looks.rest();
            return false;
        }
        if self.unreported_button.awaits_an_event() {
            self.pointer_looks.look(now);
            return true;
        }
        self.pointer_looks.is_due(now)
    }

    fn poll_primary_pointer_gesture(&mut self) -> bool {
        let active = self
            .app
            .as_ref()
            .is_some_and(AppShell::has_active_primary_gesture);
        // A robot drives its own presses: the platform pointer has no say.
        if !active || self.robot.synthetic_primary_down() {
            return false;
        }
        let action = primary_pointer_gesture_poll_action(native_window_global_pointer_state(
            &self.native_window_platform_probe,
        ));

        let (Some(window), Some(platform), Some(app)) =
            (&self.window, &self.platform, self.app.as_mut())
        else {
            return false;
        };

        let pointer = match action {
            PrimaryPointerGesturePollAction::Inactive => return false,
            PrimaryPointerGesturePollAction::ReleaseAt(position) => {
                if !self.unreported_button.is_missed(ButtonChange::Release) {
                    return false;
                }
                let event_time = app.realtime_pointer_event_time(None);
                let cursor_dirty = native_window_local_pointer_physical(
                    &self.native_window_platform_probe,
                    window,
                    position,
                )
                .is_some_and(|local| {
                    let logical = platform.pointer_position(local);
                    self.last_cursor_position = Some((logical.x, logical.y));
                    app.set_cursor_at_event_time(logical.x, logical.y, event_time)
                });
                let released = app.pointer_released_at_event_time(event_time);
                let handled = cursor_dirty || released;
                if handled {
                    self.last_frame_start_time = None;
                    request_redraw_once(window, &mut self.primary_redraw_pending);
                }
                return handled;
            }
            PrimaryPointerGesturePollAction::Pressed(pointer) => pointer,
        };

        if self.last_cursor_position.is_some() {
            return false;
        }

        let Some(local) = native_window_local_pointer_physical(
            &self.native_window_platform_probe,
            window,
            pointer.position,
        ) else {
            return false;
        };
        let logical = platform.pointer_position(local);
        self.last_cursor_position = Some((logical.x, logical.y));
        if app.set_cursor(logical.x, logical.y) {
            self.last_frame_start_time = None;
            request_redraw_once(window, &mut self.primary_redraw_pending);
            return true;
        }

        false
    }

    // Releases the native windows when the button is up and no event told of
    // it, as when the release went to somebody else.
    fn poll_native_primary_release(&mut self) -> bool {
        if !self.native_global_primary_down {
            return false;
        }
        let pointer = native_window_global_pointer_state(&self.native_window_platform_probe);
        let Some(pointer) = pointer else {
            self.native_global_primary_down = false;
            return false;
        };
        if pointer.primary_down || !self.unreported_button.is_missed(ButtonChange::Release) {
            return false;
        }
        self.native_global_primary_down = false;
        let Some(mut app) = self.app.take() else {
            return false;
        };
        let handled = self.release_native_global_primary_press(&mut app);
        self.app = Some(app);
        handled
    }

    // Presses the window over which the pointer moves with the button down
    // when no event told of that press, as when the window that got it is
    // gone.
    fn poll_missed_primary_press(&mut self) -> bool {
        let Some(window_id) = self.pointer_moved_in.take() else {
            return false;
        };
        let Some(mut app) = self.app.take() else {
            return false;
        };
        let handled = match self.press_shown_by_the_pointer(&app, window_id) {
            None => false,
            Some(_) if !self.unreported_button.is_missed(ButtonChange::Press) => {
                self.pointer_moved_in = Some(window_id);
                false
            }
            Some(_) if self.primary_window_id() == Some(window_id) => {
                self.recover_press_into_primary(&mut app)
            }
            Some(pointer) => self.recover_primary_press_into(&mut app, window_id, pointer),
        };
        self.app = Some(app);
        handled
    }

    // The platform's pointer when it holds the button down over `window_id`,
    // which knows of no press.
    fn press_shown_by_the_pointer(
        &self,
        app: &AppShell<WgpuRenderer>,
        window_id: WinitWindowId,
    ) -> Option<NativeWindowPointerState> {
        let (window, takes_a_press) = if self.primary_window_id() == Some(window_id) {
            let free = !app.has_active_primary_gesture() && !self.robot.synthetic_primary_down();
            (self.window.as_ref()?, free)
        } else {
            let native = self.native_windows.get(&window_id)?;
            let free = native.options.visible && native.active_drag.is_none();
            (&native.window, free && !self.native_global_primary_down)
        };
        if !takes_a_press {
            return None;
        }
        let platform_probe = &self.native_window_platform_probe;
        native_window_global_pointer_state(platform_probe).filter(|pointer| {
            pointer.primary_down
                && native_window_surface_contains_pointer(platform_probe, window, pointer.position)
        })
    }

    fn recover_press_into_primary(&mut self, app: &mut AppShell<WgpuRenderer>) -> bool {
        let Some(window) = &self.window else {
            return false;
        };
        log::trace!(target: "cranpose::input", "desktop pointer poll recovered primary press");
        let handled = app.pointer_pressed();
        apply_primary_pointer_button_frame_request(
            window,
            &mut self.last_frame_start_time,
            &mut self.primary_redraw_pending,
            input_frame_request(handled),
        );
        handled
    }
}
