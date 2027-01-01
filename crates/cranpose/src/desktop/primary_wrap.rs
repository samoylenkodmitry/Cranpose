// Sizes the first window to its content.

use std::rc::Rc;

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;
use winit::{dpi::Position, window::Window};

use super::{
    native_window_trace_enabled, primary_frame::update_app_with_native_window_registry,
    primary_surface::PrimarySurface, print_native_window_trace,
};
use crate::{
    app_launcher::AppSettings, desktop::requested_size::requested_size,
    native_window::NativeWindowRegistry,
};

pub(super) fn primary_wrap_request(
    content: Option<cranpose_ui::Size>,
    last: Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    let content = content.filter(|size| size.width > 0.0 && size.height > 0.0)?;
    let wanted = (content.width.ceil() as u32, content.height.ceil() as u32);
    (last != Some(wanted)).then_some(wanted)
}

pub(super) fn wrapped_content(
    settings: &AppSettings,
    app: &mut AppShell<WgpuRenderer>,
) -> Option<cranpose_ui::Size> {
    settings
        .primary_wraps_content
        .then(|| app.primary_content_size())
        .flatten()
}

pub(super) fn wrap_primary_window_to_content(
    window: &dyn Window,
    scale_factor: f64,
    content: Option<cranpose_ui::Size>,
    last: Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    let (width, height) = primary_wrap_request(content, last)?;
    trace_native_window!("primary window wraps {width}x{height}");
    let origin = window.outer_position().ok();
    let _ = window.request_surface_size(requested_size(
        window,
        width as f32,
        height as f32,
        scale_factor,
    ));
    if let Some(origin) = origin {
        window.set_outer_position(Position::Physical(origin));
    }
    Some((width, height))
}

pub(super) fn wrap_primary_window_for_frame(
    app: &mut AppShell<WgpuRenderer>,
    primary: &mut PrimarySurface<'_>,
    registry: &Rc<NativeWindowRegistry>,
    content: Option<cranpose_ui::Size>,
    last: &mut Option<(u32, u32)>,
) {
    let window = primary.window;
    let Some((width, height)) = primary_wrap_request(content, *last) else {
        return;
    };
    trace_native_window!("primary window wraps {width}x{height} with the frame it drew");
    let origin = window.outer_position().ok();
    let size = requested_size(
        window.as_ref(),
        width as f32,
        height as f32,
        primary.scale_factor,
    );
    let applied = window.request_surface_size(size);
    if let Some(origin) = origin {
        window.set_outer_position(Position::Physical(origin));
    }
    *last = Some((width, height));
    if let Some(size) = applied {
        primary.configure(app, size.width, size.height);
        update_app_with_native_window_registry(app, registry);
    }
}
