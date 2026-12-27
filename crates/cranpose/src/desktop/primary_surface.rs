use std::{sync::Arc, time::Instant};

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;
use winit::{dpi::PhysicalSize, event::WindowEvent, event_loop::ActiveEventLoop, window::Window};

use super::{
    defer_window_redraw, occlusion_leaves_a_frame_owed, primary_present::PrimaryPresent,
    request_redraw_once,
};
use crate::app_launcher::AppSettings;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ResizeReason {
    SurfaceResized,
    ScaleFactorChanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ResizeAction {
    Collapse,
    Ignore,
    UpdateViewport,
    ReconfigureSurface,
}

fn surface_resize_action(
    configured_extent: Option<(u32, u32)>,
    next: (u32, u32),
    reason: ResizeReason,
) -> ResizeAction {
    if next.0 == 0 || next.1 == 0 {
        return ResizeAction::Collapse;
    }
    let unchanged = configured_extent == Some(next);
    match (reason, unchanged) {
        (ResizeReason::SurfaceResized, true) => ResizeAction::Ignore,
        (ResizeReason::ScaleFactorChanged, true) => ResizeAction::UpdateViewport,
        (_, false) => ResizeAction::ReconfigureSurface,
    }
}

// The primary window's surface, its configuration and the viewport a
// headless run asks for in place of the window's.
pub(super) struct PrimarySurface<'a> {
    pub(super) window: &'a Arc<dyn Window>,
    pub(super) surface: &'a mut PrimaryPresent,
    pub(super) config: &'a mut wgpu::SurfaceConfiguration,
    pub(super) viewport_override: Option<(f32, f32)>,
}

impl PrimarySurface<'_> {
    // Configures the surface at `width` by `height` and gives `app` the
    // viewport that size shows.
    pub(super) fn configure(&mut self, app: &mut AppShell<WgpuRenderer>, width: u32, height: u32) {
        if width == 0 || height == 0 {
            self.surface.mark_collapsed();
            return;
        }
        let viewport = viewport_for_surface_size(
            self.viewport_override,
            width,
            height,
            self.window.scale_factor(),
        );
        configure_app_surface_size(app, self.surface, self.config, width, height, viewport);
    }

    // Updates `app`'s logical viewport for `width` by `height` without
    // recreating the swapchain when the physical surface extent did not change.
    pub(super) fn update_viewport(
        &mut self,
        app: &mut AppShell<WgpuRenderer>,
        width: u32,
        height: u32,
    ) {
        let viewport = viewport_for_surface_size(
            self.viewport_override,
            width,
            height,
            self.window.scale_factor(),
        );
        update_app_viewport(app, width, height, viewport);
    }

    pub(super) fn apply_resize(
        &mut self,
        app: &mut AppShell<WgpuRenderer>,
        size: PhysicalSize<u32>,
        reason: ResizeReason,
        primary_surface_dirty: &mut bool,
        primary_redraw_pending: &mut bool,
    ) {
        let (width, height) = (size.width, size.height);
        match surface_resize_action(self.surface.configured_extent(), (width, height), reason) {
            ResizeAction::Collapse => {
                self.surface.mark_collapsed();
                return;
            }
            ResizeAction::Ignore => return,
            ResizeAction::UpdateViewport => self.update_viewport(app, width, height),
            ResizeAction::ReconfigureSurface => self.configure(app, width, height),
        }
        *primary_surface_dirty = true;
        *primary_redraw_pending = false;
        request_redraw_once(self.window, primary_redraw_pending);
    }

    // Whether the window draws no frame on this redraw: `gate` holds it
    // back, or the window presents on the present thread and the thread
    // takes no frame now; the loop composes the next frame once the thread
    // returns one.
    pub(super) fn defers_redraw(
        &mut self,
        app: &mut AppShell<WgpuRenderer>,
        event_loop: &dyn ActiveEventLoop,
        gate: Option<Option<Instant>>,
    ) -> bool {
        defer_window_redraw(event_loop, gate) || !self.surface.has_credit(app.renderer())
    }
}

fn configure_app_surface_size(
    app: &mut AppShell<WgpuRenderer>,
    surface: &mut PrimaryPresent,
    surface_config: &mut wgpu::SurfaceConfiguration,
    width: u32,
    height: u32,
    viewport: (f32, f32),
) {
    if width == 0 || height == 0 {
        return;
    }

    surface_config.width = width;
    surface_config.height = height;
    if !surface.configure(app.renderer(), surface_config) {
        log::error!("desktop surface resize skipped: GPU renderer is not initialized");
        return;
    }
    update_app_viewport(app, width, height, viewport);
}

fn update_app_viewport(
    app: &mut AppShell<WgpuRenderer>,
    width: u32,
    height: u32,
    viewport: (f32, f32),
) {
    let (logical_width, logical_height) = viewport;
    app.set_buffer_size(width, height);
    app.set_viewport(logical_width, logical_height);
    cranpose_services::publish_host_surface_size(
        cranpose_services::host_surface::HostSurfaceSize {
            width: logical_width,
            height: logical_height,
            scale: if logical_width > 0.0 {
                width as f32 / logical_width
            } else {
                1.0
            },
        },
    );
}

pub(super) fn surface_logical_viewport_size(
    width: u32,
    height: u32,
    scale_factor: f64,
) -> (f32, f32) {
    (
        width as f32 / scale_factor as f32,
        height as f32 / scale_factor as f32,
    )
}

pub(super) fn headless_requested_viewport(settings: &AppSettings) -> Option<(f32, f32)> {
    settings.headless.then_some((
        settings.initial_width.max(1) as f32,
        settings.initial_height.max(1) as f32,
    ))
}

fn viewport_for_surface_size(
    requested_viewport: Option<(f32, f32)>,
    width: u32,
    height: u32,
    scale_factor: f64,
) -> (f32, f32) {
    requested_viewport.unwrap_or_else(|| surface_logical_viewport_size(width, height, scale_factor))
}

pub(super) fn present_primary_frame_owed_while_hidden(
    event: &WindowEvent,
    primary: &PrimarySurface<'_>,
    surface_dirty: &mut bool,
    redraw_pending: &mut bool,
) {
    if let WindowEvent::Occluded(occluded) = event
        && occlusion_leaves_a_frame_owed(*occluded)
    {
        if let Some(surface) = primary.surface.inline() {
            surface.forget_presented_images();
        }
        *surface_dirty = true;
        *redraw_pending = false;
        request_redraw_once(primary.window, redraw_pending);
    }
}

pub(super) fn primary_viewport_for_surface_size(
    settings: &AppSettings,
    width: u32,
    height: u32,
    scale_factor: f64,
) -> (f32, f32) {
    viewport_for_surface_size(
        headless_requested_viewport(settings),
        width,
        height,
        scale_factor,
    )
}

#[cfg(test)]
#[path = "tests/primary_surface_tests.rs"]
mod tests;
