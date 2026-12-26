use std::{sync::Arc, thread::JoinHandle};

use winit::window::Window;

use crate::app_launcher::LaunchError;

pub(crate) type OpenedDevice = Result<(wgpu::Device, wgpu::Queue), wgpu::RequestDeviceError>;

// The device an app's first window draws with, requested on a thread of its
// own as the app starts, while the platform starts its event loop: on an Apple
// M5 the device took 10 to 12 ms, and the event loop 40 ms before the window
// could be made. The device draws nothing before a window has it.
pub(crate) struct GpuStart(Option<JoinHandle<Option<OpenedGpu>>>);

pub(crate) struct OpenedGpu {
    pub(crate) instance: wgpu::Instance,
    pub(crate) adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
}

impl GpuStart {
    pub(crate) fn open(
        request_device: impl FnOnce(&wgpu::Adapter) -> OpenedDevice + Send + 'static,
    ) -> Self {
        let opening = std::thread::Builder::new()
            .name("cranpose-gpu-start".into())
            .spawn(move || {
                let instance = crate::wgpu_surface::new_instance();
                let adapter = crate::wgpu_surface::request_adapter(&instance, None).ok()?;
                let (device, queue) = request_device(&adapter).ok()?;
                Some(OpenedGpu {
                    instance,
                    adapter,
                    device,
                    queue,
                })
            });
        Self(opening.ok())
    }

    // The GPU that `window` draws with, and the window's surface on it: the one
    // opened since the start, or else one opened now.
    pub(crate) fn for_window(
        &mut self,
        window: &Arc<dyn Window>,
        request_device: impl FnOnce(&wgpu::Adapter) -> OpenedDevice,
    ) -> Result<(OpenedGpu, wgpu::Surface<'static>), LaunchError> {
        if let Some(opened) = self.opened_for(window) {
            return Ok(opened);
        }
        let (instance, surface, adapter) =
            crate::wgpu_surface::create_wgpu_surface_and_adapter(window)?;
        let (device, queue) = request_device(&adapter).map_err(LaunchError::DeviceCreate)?;
        Ok((
            OpenedGpu {
                instance,
                adapter,
                device,
                queue,
            },
            surface,
        ))
    }

    // The GPU opened since the start, when its adapter presents to `window`.
    fn opened_for(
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
