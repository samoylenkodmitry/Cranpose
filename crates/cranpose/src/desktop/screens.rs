//! The displays `cranpose_services::screens` reports on the desktop, read
//! from winit's monitors through the primary window.

use std::sync::Arc;

use cranpose_services::{Screen, ScreenId, Screens};
use winit::{monitor::MonitorHandle, window::Window};

use super::display_mode::DisplayMode;

struct DesktopScreens {
    window: Arc<dyn Window>,
}

impl Screens for DesktopScreens {
    fn screens(&self) -> Vec<Screen> {
        self.window
            .available_monitors()
            .filter_map(|monitor| screen(&monitor))
            .collect()
    }
}

pub(super) fn register(window: Arc<dyn Window>) {
    cranpose_services::set_platform_screens(Arc::new(DesktopScreens { window }));
}

// The monitor in the logical coordinates windows are placed in: winit gives
// its position and size in its own physical pixels.
pub(super) fn screen(monitor: &MonitorHandle) -> Option<Screen> {
    let position = monitor.position()?;
    let scale = monitor.scale_factor() as f32;
    if scale <= 0.0 {
        return None;
    }
    let size = DisplayMode::of(monitor)?.size;
    Some(Screen {
        id: ScreenId::new(monitor.native_id()),
        x: position.x as f32 / scale,
        y: position.y as f32 / scale,
        width: size.width as f32 / scale,
        height: size.height as f32 / scale,
        scale,
    })
}
