use std::sync::Arc;

use winit::window::Window;

// The device a desktop app's primary window draws with, requested on a thread
// of its own as the app starts, while the platform starts its event loop: on
// an Apple M5 the device took 10 to 12 ms, and the event loop 40 ms before the
// window could be made.
pub(super) struct GpuStart(Option<std::thread::JoinHandle<Option<OpenedGpu>>>);

pub(super) struct OpenedGpu {
    pub(super) instance: wgpu::Instance,
    pub(super) adapter: wgpu::Adapter,
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
}

impl GpuStart {
    pub(super) fn open(requirements: crate::gpu_context::GpuRequirements) -> Self {
        let opening = std::thread::Builder::new()
            .name("cranpose-gpu-start".into())
            .spawn(move || {
                let instance = crate::wgpu_surface::new_instance();
                let adapter = crate::wgpu_surface::request_adapter(&instance, None).ok()?;
                let (device, queue) = request_primary_device(&adapter, requirements).ok()?;
                Some(OpenedGpu {
                    instance,
                    adapter,
                    device,
                    queue,
                })
            });
        Self(opening.ok())
    }

    // The opened GPU with `window`'s surface, when its adapter presents to that
    // surface.
    pub(super) fn for_window(
        &mut self,
        window: &Arc<dyn Window>,
    ) -> Option<(OpenedGpu, wgpu::Surface<'static>)> {
        let gpu = self.0.take()?.join().ok()??;
        let surface = gpu.instance.create_surface(Arc::clone(window)).ok()?;
        surface.keep_presented_images(true);
        gpu.adapter
            .is_surface_supported(&surface)
            .then_some((gpu, surface))
    }
}

// The device the primary window draws with, on `adapter`.
pub(super) fn request_primary_device(
    adapter: &wgpu::Adapter,
    requirements: crate::gpu_context::GpuRequirements,
) -> Result<(wgpu::Device, wgpu::Queue), wgpu::RequestDeviceError> {
    let features =
        cranpose_render_wgpu::optional_device_features(adapter) | requirements.features_on(adapter);
    let limits = requirements.limits_on(adapter, wgpu::Limits::default());
    let desc = crate::gpu_limits::device_descriptor("Main Device", features, limits);
    pollster::block_on(adapter.request_device(&desc))
}
