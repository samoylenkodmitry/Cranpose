//! The video mode a display shows now, or none for a display that is gone.

use std::num::NonZeroU32;

use winit::{dpi::PhysicalSize, monitor::MonitorHandle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DisplayMode {
    pub(super) size: PhysicalSize<u32>,
    pub(super) refresh_rate_millihertz: Option<NonZeroU32>,
}

impl DisplayMode {
    #[cfg(not(target_os = "macos"))]
    pub(super) fn of(monitor: &MonitorHandle) -> Option<Self> {
        let mode = monitor.current_video_mode()?;
        Some(Self {
            size: mode.size(),
            refresh_rate_millihertz: mode.refresh_rate_millihertz(),
        })
    }

    // winit's `current_video_mode` panics on macOS for a display unplugged
    // after the handle was taken. CoreGraphics gives no mode for it.
    #[cfg(target_os = "macos")]
    pub(super) fn of(monitor: &MonitorHandle) -> Option<Self> {
        use objc2_core_graphics::{CGDisplayCopyDisplayMode, CGDisplayMode};

        let display = u32::try_from(monitor.native_id()).ok()?;
        let mode = CGDisplayCopyDisplayMode(display)?;
        let hertz = CGDisplayMode::refresh_rate(Some(&mode));
        Some(Self {
            size: PhysicalSize::new(
                CGDisplayMode::pixel_width(Some(&mode)) as u32,
                CGDisplayMode::pixel_height(Some(&mode)) as u32,
            ),
            refresh_rate_millihertz: NonZeroU32::new((hertz * 1000.0).round() as u32),
        })
    }
}
