use crate::{gpu_context::GpuRequirements, gpu_start::OpenedDevice};

// The device the primary window draws with, on `adapter`.
pub(super) fn request_primary_device(
    adapter: &wgpu::Adapter,
    requirements: GpuRequirements,
) -> OpenedDevice {
    let features =
        cranpose_render_wgpu::optional_device_features(adapter) | requirements.features_on(adapter);
    let limits = requirements.limits_on(adapter, wgpu::Limits::default());
    let desc = crate::gpu_limits::device_descriptor("Main Device", features, limits);
    pollster::block_on(adapter.request_device(&desc))
}
