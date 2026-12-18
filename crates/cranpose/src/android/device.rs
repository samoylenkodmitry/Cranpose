use std::sync::Arc;

use ndk::native_window::NativeWindow;

use super::surface::{AndroidSurfaceError, create_android_wgpu_surface};
use crate::{GpuContext, app_launcher::AndroidGpuBackend, shared_gpu::ProcessGpuOwner};

// Single GPU device shared by the Android activity, IME service, and update prewarmer.
static SHARED_GPU: ProcessGpuOwner<AndroidGpuBackend> = ProcessGpuOwner::new();

pub(crate) fn resolve_backend(configured: AndroidGpuBackend) -> AndroidGpuBackend {
    let override_value =
        cranpose_core::debug_toggles::debug_toggle_os("CRANPOSE_ANDROID_GPU_BACKEND");
    configured.with_override(override_value.as_deref().and_then(std::ffi::OsStr::to_str))
}

// The device Cranpose asks an Android adapter for.
pub(crate) fn android_device(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    crate::gpu_limits::device_descriptor(
        "Android Device",
        cranpose_render_wgpu::optional_device_features(adapter),
        crate::gpu_limits::mobile_device_limits(adapter.limits()),
    )
}

// Opens the device that Cranpose asks `adapter` for. An app built with the `video` feature opens
// it with the extensions that import a decoder's hardware buffers, where the adapter has them.
pub(crate) fn request_device(
    adapter: &wgpu::Adapter,
) -> Result<(wgpu::Device, wgpu::Queue), wgpu::RequestDeviceError> {
    let descriptor = android_device(adapter);
    #[cfg(feature = "video")]
    if let Some(device) = super::hardware_buffer_device::request_device(adapter, &descriptor) {
        return Ok(device);
    }
    pollster::block_on(adapter.request_device(&descriptor))
}

// Returns the process-wide Android GPU for `backend`, creating it once until device loss.
// When `compatible_window` is given and a new device is created, returns its surface so the
// caller does not attach a second swapchain to the same `ANativeWindow`.
pub(crate) fn acquire_shared_gpu(
    backend: AndroidGpuBackend,
    prebuilt_instance: Option<wgpu::Instance>,
    compatible_window: Option<&NativeWindow>,
) -> Result<(GpuContext, Option<wgpu::Surface<'static>>), AndroidSurfaceError> {
    let (gpu, created_surface) =
        SHARED_GPU.acquire(backend, || -> Result<_, AndroidSurfaceError> {
            let instance = prebuilt_instance.unwrap_or_else(|| {
                let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
                descriptor.backends = backend.wgpu_backends();
                descriptor.flags = wgpu::InstanceFlags::empty();
                wgpu::Instance::new(descriptor)
            });
            let surface = match compatible_window {
                Some(window) => Some(create_android_wgpu_surface(&instance, window.clone())?),
                None => None,
            };
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: surface.as_ref(),
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                }))?;
            let adapter_info = adapter.get_info();
            if let Some(data_dir) = super::host::internal_data_path() {
                super::keep_pipeline_cache_in(&data_dir);
            }
            super::name_pipeline_cache_file(&adapter_info);
            super::seed_pipeline_cache();
            let (device, queue) = request_device(&adapter)?;
            log::info!(
                "[gpu-device] created shared Android device ({:?})",
                adapter_info.backend
            );
            Ok((
                GpuContext {
                    instance,
                    adapter,
                    device: Arc::new(device),
                    queue: Arc::new(queue),
                },
                surface,
            ))
        })?;
    if created_surface.is_none() {
        log::info!("[gpu-device] reusing shared Android device ({backend:?})");
    }
    Ok((gpu, created_surface.flatten()))
}

// Returns the process-wide Android GPU for headless hosts, retrying OpenGL ES if Vulkan is absent.
pub(crate) fn shared_gpu(configured: AndroidGpuBackend) -> Result<GpuContext, AndroidSurfaceError> {
    let backend = resolve_backend(configured);
    match acquire_shared_gpu(backend, None, None) {
        Err(AndroidSurfaceError::RequestAdapter(error))
            if backend != AndroidGpuBackend::OpenGlEs =>
        {
            log::warn!("No compatible Vulkan adapter ({error}); retrying with a fresh GL instance");
            acquire_shared_gpu(AndroidGpuBackend::OpenGlEs, None, None).map(|(gpu, _)| gpu)
        }
        result => result.map(|(gpu, _)| gpu),
    }
}

// Clears the process-wide Android GPU only when it still references `lost`.
pub(crate) fn invalidate_shared_gpu(lost: &Arc<wgpu::Device>) {
    SHARED_GPU.invalidate(lost);
}
