//! When the desktop windows draw their frames: the pacing mode's frame
//! interval and surface configuration, and the anchor each frame's start
//! sets for the next one.

use std::time::{Duration, Instant};

use cranpose_app_shell::FramePacingMode;

use super::desktop_present_mode;

pub(super) fn apply_frame_pacing_mode(
    device: &wgpu::Device,
    surface: &wgpu::Surface<'static>,
    surface_config: &mut wgpu::SurfaceConfiguration,
    surface_caps: Option<&wgpu::SurfaceCapabilities>,
    mode: FramePacingMode,
    vsync_interval: Duration,
) {
    if pace_surface_config(surface_config, surface_caps, mode, vsync_interval) {
        surface.configure(device, surface_config);
    }
}

// Gives `surface_config` the present mode and frame latency of `mode`;
// true when they changed, so the surface takes the new configuration.
pub(super) fn pace_surface_config(
    surface_config: &mut wgpu::SurfaceConfiguration,
    surface_caps: Option<&wgpu::SurfaceCapabilities>,
    mode: FramePacingMode,
    vsync_interval: Duration,
) -> bool {
    let Some(caps) = surface_caps else {
        log::error!(
            "desktop surface pacing not applied for {}: surface capabilities are unknown",
            mode.label()
        );
        return false;
    };
    let present_mode = desktop_present_mode(caps, mode);
    let frame_latency = desired_frame_latency(mode, vsync_interval);
    if surface_config.present_mode == present_mode
        && surface_config.desired_maximum_frame_latency == frame_latency
    {
        return false;
    }
    surface_config.present_mode = present_mode;
    surface_config.desired_maximum_frame_latency = frame_latency;
    crate::present_mode::log_desktop_present_mode(mode, present_mode, caps);
    true
}

pub(super) fn desired_frame_latency(mode: FramePacingMode, vsync_interval: Duration) -> u32 {
    match mode {
        FramePacingMode::Vsync | FramePacingMode::NoVsync => 2,
        FramePacingMode::Hard60 | FramePacingMode::Hard120 => {
            match frame_interval_for_mode(mode, vsync_interval) {
                Some(interval) if interval >= vsync_interval => 1,
                _ => 2,
            }
        }
    }
}

pub(super) fn frame_interval_for_mode(
    mode: FramePacingMode,
    vsync_interval: Duration,
) -> Option<Duration> {
    match mode {
        FramePacingMode::Vsync => Some(vsync_interval),
        FramePacingMode::Hard60 => Some(Duration::from_nanos(16_666_667)),
        FramePacingMode::Hard120 => Some(Duration::from_nanos(8_333_333)),
        FramePacingMode::NoVsync => None,
    }
}

pub(super) fn next_frame_anchor(
    previous: Option<Instant>,
    frame_started_at: Instant,
    interval: Option<Duration>,
) -> Instant {
    let (Some(previous), Some(interval)) = (previous, interval) else {
        return frame_started_at;
    };
    if interval.is_zero() {
        return frame_started_at;
    }
    let anchor = previous + interval;
    if frame_started_at.saturating_duration_since(anchor) >= interval {
        frame_started_at
    } else {
        anchor
    }
}

pub(super) fn presented_frame_anchor(
    anchor: Instant,
    interval: Option<Duration>,
    acquire_duration: Duration,
) -> Instant {
    match interval {
        Some(interval) if acquire_duration >= interval / 2 => {
            anchor + acquire_duration.min(interval)
        }
        _ => anchor,
    }
}
