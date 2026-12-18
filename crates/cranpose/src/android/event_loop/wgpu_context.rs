use std::sync::Arc;

use ndk::native_window::NativeWindow;

use super::{AndroidGpuSetup, GpuResources, create_android_surface_config};
use crate::{
    android::surface::{AndroidSurfaceError, create_android_wgpu_surface},
    app_launcher::AndroidGpuBackend,
};

pub(super) struct AndroidWgpuContext {
    pub(super) instance: wgpu::Instance,
    pub(super) backend: AndroidGpuBackend,
}

impl AndroidWgpuContext {
    pub(super) fn new(backend: AndroidGpuBackend) -> Self {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backend.wgpu_backends();
        descriptor.flags = wgpu::InstanceFlags::empty();
        Self {
            instance: wgpu::Instance::new(descriptor),
            backend,
        }
    }
}

pub(super) fn create_android_gpu_resources(
    wgpu_context: &mut AndroidWgpuContext,
    existing_resources: Option<GpuResources>,
    native_window: NativeWindow,
    width: u32,
    height: u32,
) -> Result<AndroidGpuSetup, AndroidSurfaceError> {
    if let Some(mut resources) = existing_resources {
        if !resources.device.is_valid() {
            crate::android::device::invalidate_shared_gpu(&resources.device);
        } else {
            if resources.draws_into(&native_window) {
                resources.config.width = width;
                resources.config.height = height;
                return Ok(AndroidGpuSetup {
                    resources,
                    surface: None,
                    renderer_needs_init: false,
                });
            }
            return create_android_gpu_resources_for_existing_device(
                &wgpu_context.instance,
                &resources,
                native_window,
                width,
                height,
            );
        }
    }

    let (gpu, surface) =
        crate::android::device::acquire_shared_gpu(wgpu_context.backend, Some(&native_window))?;
    wgpu_context.instance = gpu.instance;
    let surface = match surface {
        Some(surface) => surface,
        None => create_android_wgpu_surface(&wgpu_context.instance, native_window.clone())?,
    };
    let backend = gpu.adapter.get_info().backend;
    let config = create_android_surface_config(&surface, &gpu.adapter, width, height)?;

    Ok(AndroidGpuSetup {
        resources: GpuResources {
            surface: None,
            native_window: Some(native_window),
            adapter: Arc::new(gpu.adapter),
            device: gpu.device,
            queue: gpu.queue,
            surface_format: crate::surface_format::display_surface_view_format(config.format),
            backend,
            config,
            surface_dirty: true,
        },
        surface: Some(surface),
        renderer_needs_init: true,
    })
}

fn create_android_gpu_resources_for_existing_device(
    instance: &wgpu::Instance,
    existing: &GpuResources,
    native_window: NativeWindow,
    width: u32,
    height: u32,
) -> Result<AndroidGpuSetup, AndroidSurfaceError> {
    let surface = create_android_wgpu_surface(instance, native_window.clone())?;
    let config = create_android_surface_config(&surface, &existing.adapter, width, height)?;
    let renderer_needs_init = crate::surface_format::display_surface_view_format(config.format)
        != existing.surface_format;

    Ok(AndroidGpuSetup {
        resources: GpuResources {
            surface: None,
            native_window: Some(native_window),
            adapter: Arc::clone(&existing.adapter),
            device: Arc::clone(&existing.device),
            queue: Arc::clone(&existing.queue),
            surface_format: crate::surface_format::display_surface_view_format(config.format),
            backend: existing.backend,
            config,
            surface_dirty: true,
        },
        surface: Some(surface),
        renderer_needs_init,
    })
}
