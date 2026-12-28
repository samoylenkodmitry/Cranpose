// Windows on an X server without a compositor. The server keeps no copy of
// what another window covers and sends a redraw when the cover goes, for which
// the app has nothing new to draw.

use winit::{event::WindowEvent, window::WindowId};

use super::App;

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the uncovered windows in their module"
)]
impl App {
    // Makes a redraw that the app did not ask for present the window's whole
    // picture, at once.
    pub(super) fn show_uncovered_window(&mut self, id: WindowId, event: &WindowEvent) {
        if !matches!(event, WindowEvent::RedrawRequested) {
            return;
        }
        let probe = &self.native_window_platform_probe;
        if self.primary_window_id() == Some(id) {
            let asked = self.wakes.take_asked() | self.primary_redraw_pending;
            if !asked
                && !self.primary_initial_present_pending
                && self
                    .window
                    .as_ref()
                    .is_some_and(|w| probe.loses_what_is_covered(w))
            {
                self.primary_surface_dirty = true;
                self.last_frame_start_time = None;
            }
        } else if let Some(native) = self.native_windows.get_mut(&id)
            && !native.redraw_asked.take()
            && probe.loses_what_is_covered(&native.window)
        {
            native.surface_dirty = true;
            native.last_frame_start_time = None;
        }
    }
}
