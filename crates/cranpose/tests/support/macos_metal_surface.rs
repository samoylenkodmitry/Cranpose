#![expect(
    unsafe_code,
    reason = "creates an offscreen CAMetalLayer to obtain a wgpu::SurfaceTexture"
)]

use std::{ffi::c_void, sync::Arc};

use cranpose::GpuContext;
use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};

pub(super) struct OffscreenSurface {
    pub(super) surface: wgpu::Surface<'static>,
    _layer: Retained<AnyObject>,
    pub(super) gpu: GpuContext,
    pub(super) format: wgpu::TextureFormat,
}

impl OffscreenSurface {
    pub(super) fn new(side: u32) -> Self {
        let class = AnyClass::get(c"CAMetalLayer").expect("CAMetalLayer class");
        // SAFETY: `CAMetalLayer` returns a retained instance from `+new`.
        let layer: Retained<AnyObject> = unsafe { msg_send![class, new] };
        let ptr = Retained::as_ptr(&layer).cast_mut().cast::<c_void>();
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::METAL;
        let instance = wgpu::Instance::new(desc);
        // SAFETY: `_layer` stays retained inside `Self` and drops after `surface`.
        let surface = unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(ptr))
                .expect("Metal surface")
        };
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .expect("Metal adapter");
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("Metal device");
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let config = surface
            .get_default_config(&adapter, side, side)
            .expect("default surface config");
        surface.configure(
            &device,
            &wgpu::SurfaceConfiguration {
                format,
                view_formats: vec![],
                ..config
            },
        );
        Self {
            surface,
            _layer: layer,
            gpu: GpuContext {
                instance,
                adapter,
                device: Arc::new(device),
                queue: Arc::new(queue),
            },
            format,
        }
    }

    pub(super) fn acquire(&self) -> wgpu::SurfaceTexture {
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            other => panic!("unexpected surface acquire status: {other:?}"),
        }
    }
}
