use crate::{app_launcher::LaunchError, gpu_start::OpenedDevice};

// The device that an app or its keyboard opens on `adapter`, at launch and
// after a loss.
pub(super) fn request_ios_device(adapter: &wgpu::Adapter) -> OpenedDevice {
    pollster::block_on(adapter.request_device(&ios_device_descriptor(adapter)))
}

fn ios_device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    crate::gpu_limits::device_descriptor(
        "Cranpose iOS Device",
        cranpose_render_wgpu::optional_device_features(adapter),
        crate::gpu_limits::mobile_device_limits(adapter.limits()),
    )
}

pub(super) fn ios_surface_config(
    surface: &wgpu::Surface<'static>,
    adapter: &wgpu::Adapter,
    width: u32,
    height: u32,
) -> Result<wgpu::SurfaceConfiguration, LaunchError> {
    ios_surface_config_with_latency(surface, adapter, width, height, 2)
}

pub(super) fn ios_surface_config_with_latency(
    surface: &wgpu::Surface<'static>,
    adapter: &wgpu::Adapter,
    width: u32,
    height: u32,
    desired_maximum_frame_latency: u32,
) -> Result<wgpu::SurfaceConfiguration, LaunchError> {
    let caps = surface.get_capabilities(adapter);
    let format = crate::surface_format::select_display_surface_format(&caps.formats)
        .ok_or(LaunchError::NoSurfaceFormat)?;
    let alpha_mode = caps
        .alpha_modes
        .first()
        .copied()
        .ok_or(LaunchError::NoSurfaceAlphaMode)?;
    let present_mode = crate::present_mode::select_present_mode(&caps);
    Ok(crate::wgpu_surface::root_surface_config(
        &caps,
        format,
        (width, height),
        present_mode,
        alpha_mode,
        desired_maximum_frame_latency,
    ))
}
