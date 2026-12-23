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
        let width = u32::try_from(CGDisplayMode::pixel_width(Some(&mode))).ok()?;
        let height = u32::try_from(CGDisplayMode::pixel_height(Some(&mode))).ok()?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the cast saturates, and a rate below zero counts as none"
        )]
        let millihertz = (CGDisplayMode::refresh_rate(Some(&mode)) * 1000.0).round() as u32;
        Some(Self {
            size: PhysicalSize::new(width, height),
            refresh_rate_millihertz: NonZeroU32::new(millihertz)
                .or_else(|| highest_rate_millihertz(display)),
        })
    }
}

// The highest rate of `display`, for one whose mode names no rate.
#[cfg(target_os = "macos")]
fn highest_rate_millihertz(display: u32) -> Option<NonZeroU32> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    use objc2_foundation::{NSNumber, ns_string};

    let number = |screen: &NSScreen| {
        let value = screen
            .deviceDescription()
            .objectForKey(ns_string!("NSScreenNumber"))?;
        Some(value.downcast::<NSNumber>().ok()?.as_u32())
    };
    let screen = NSScreen::screens(MainThreadMarker::new()?)
        .into_iter()
        .find(|screen| number(screen) == Some(display))?;
    let hertz = u32::try_from(screen.maximumFramesPerSecond()).ok()?;
    NonZeroU32::new(hertz.saturating_mul(1000))
}
