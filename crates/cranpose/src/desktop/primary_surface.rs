use std::sync::Arc;

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;
use winit::{
    dpi::{LogicalSize, Position},
    window::Window,
};

use super::{native_window_trace_enabled, print_native_window_trace, request_redraw_once};
use crate::app_launcher::AppSettings;

// The primary window's surface, its configuration and the viewport a
// headless run asks for in place of the window's.
pub(super) struct PrimarySurface<'a> {
    pub(super) window: &'a Arc<dyn Window>,
    pub(super) surface: &'a wgpu::Surface<'static>,
    pub(super) config: &'a mut wgpu::SurfaceConfiguration,
    pub(super) viewport_override: Option<(f32, f32)>,
}

impl PrimarySurface<'_> {
    fn viewport_for(&self, width: u32, height: u32) -> (f32, f32) {
        viewport_for_surface_size(
            self.viewport_override,
            width,
            height,
            self.window.scale_factor(),
        )
    }

    // Configures the surface at `width` by `height` and gives `app` the
    // viewport that size shows.
    pub(super) fn configure(&mut self, app: &mut AppShell<WgpuRenderer>, width: u32, height: u32) {
        let viewport = self.viewport_for(width, height);
        configure_app_surface_size(app, self.surface, self.config, width, height, viewport);
    }
}

fn configure_app_surface_size(
    app: &mut AppShell<WgpuRenderer>,
    surface: &wgpu::Surface<'static>,
    surface_config: &mut wgpu::SurfaceConfiguration,
    width: u32,
    height: u32,
    viewport: (f32, f32),
) {
    if width == 0 || height == 0 {
        return;
    }

    let Some(device) = app.renderer().try_device() else {
        log::error!("desktop surface resize skipped: GPU renderer is not initialized");
        return;
    };
    surface_config.width = width;
    surface_config.height = height;
    surface.configure(device, surface_config);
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

pub(super) fn apply_primary_surface_resize(
    app: &mut AppShell<WgpuRenderer>,
    primary: &mut PrimarySurface<'_>,
    width: u32,
    height: u32,
    primary_surface_dirty: &mut bool,
    primary_redraw_pending: &mut bool,
) {
    if width == 0 || height == 0 {
        return;
    }
    let viewport = primary.viewport_for(width, height);
    let surface_changed = (primary.config.width, primary.config.height) != (width, height);
    let viewport_changed = app.viewport_size() != viewport || app.buffer_size() != (width, height);
    if !surface_changed && !viewport_changed {
        return;
    }
    if surface_changed {
        configure_app_surface_size(
            app,
            primary.surface,
            primary.config,
            width,
            height,
            viewport,
        );
    } else {
        update_app_viewport(app, width, height, viewport);
    }
    *primary_surface_dirty = true;
    *primary_redraw_pending = false;
    request_redraw_once(primary.window, primary_redraw_pending);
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

pub(super) fn primary_wrap_request(
    content: Option<cranpose_ui::Size>,
    last: Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    let content = content.filter(|size| size.width > 0.0 && size.height > 0.0)?;
    let wanted = (content.width.ceil() as u32, content.height.ceil() as u32);
    (last != Some(wanted)).then_some(wanted)
}

pub(super) fn wrap_primary_window_to_content(
    window: &dyn Window,
    app: &mut AppShell<WgpuRenderer>,
    wraps_content: bool,
    last: Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    let content = wraps_content.then(|| app.primary_content_size()).flatten();
    let (width, height) = primary_wrap_request(content, last)?;
    trace_native_window!("primary window wraps {width}x{height}");
    let origin = window.outer_position().ok();
    let _ = window.request_surface_size(LogicalSize::new(width as f64, height as f64).into());
    if let Some(origin) = origin {
        window.set_outer_position(Position::Physical(origin));
    }
    Some((width, height))
}
