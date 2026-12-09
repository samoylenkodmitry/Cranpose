use std::sync::Arc;

use cranpose_render_wgpu::optional_device_features;

#[derive(Clone, Copy)]
#[allow(dead_code, reason = "each bench selects its own limits variant")]
pub(super) enum DeviceLimits {
    Default,
    Adapter,
}

pub(super) fn create_device(
    label: &str,
    limits: DeviceLimits,
    preference: wgpu::PowerPreference,
) -> Option<(wgpu::Adapter, Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::from_env().unwrap_or_else(wgpu::Backends::all);
    let instance = wgpu::Instance::new(descriptor);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::from_env().unwrap_or(preference),
        ..Default::default()
    }))
    .or_else(|_| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: true,
            ..Default::default()
        }))
    })
    .ok()?;
    let required_limits = match limits {
        DeviceLimits::Default => wgpu::Limits::default(),
        DeviceLimits::Adapter => adapter.limits(),
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some(label),
        required_features: optional_device_features(&adapter),
        required_limits,
        default_queue: wgpu::QueueDescriptor::default(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
    }))
    .ok()?;
    Some((adapter, Arc::new(device), Arc::new(queue)))
}
