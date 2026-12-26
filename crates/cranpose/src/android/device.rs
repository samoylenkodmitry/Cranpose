use std::sync::Arc;

use ndk::native_window::NativeWindow;

use super::surface::{AndroidSurfaceError, create_android_wgpu_surface};
use crate::{
    GpuContext, app_launcher::AndroidGpuBackend, gpu_context::GpuContextSlot,
    shared_gpu::ProcessGpuOwner,
};

// Single GPU device shared by the Android activity, IME service, and update prewarmer.
static SHARED_GPU: ProcessGpuOwner<AndroidGpuBackend> = ProcessGpuOwner::new();

fn resolve_backend(configured: AndroidGpuBackend) -> AndroidGpuBackend {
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

// Opens the process-wide GPU for `configured` on a thread of its own, once a process, so that the
// device is ready when the first window comes. `shared_gpu` waits for an opening that runs, and
// opens what this one could not.
pub(super) fn open_ahead(configured: AndroidGpuBackend) {
    static OPENED: std::sync::Once = std::sync::Once::new();
    OPENED.call_once(|| {
        let opening = std::thread::Builder::new()
            .name("cranpose-gpu-open".to_owned())
            .spawn(move || {
                if let Err(error) = shared_gpu(configured) {
                    log::warn!("[gpu-device] no device ahead of the window: {error}");
                }
            });
        if let Err(error) = opening {
            log::warn!("[gpu-device] no thread to open a device ahead of the window: {error}");
        }
    });
}

// Returns the process-wide Android GPU for `configured`, creating it once until device loss.
// Vulkan asks every Android device and queue family to present to any window, so the adapter needs
// no window to fit; `shared_gpu_for_window` serves a driver that breaks this.
pub(crate) fn shared_gpu(configured: AndroidGpuBackend) -> Result<GpuContext, AndroidSurfaceError> {
    acquire(configured, None)
}

// What the composition reads the GPU context from. A read before the window
// waits for the device.
pub(super) fn context_slot(configured: AndroidGpuBackend) -> GpuContextSlot {
    GpuContextSlot::opening(move || shared_gpu(configured).ok())
}

// Opens a device whose adapter draws into `window` in place of `unfit`, which does not.
pub(crate) fn shared_gpu_for_window(
    configured: AndroidGpuBackend,
    unfit: &GpuContext,
    window: &NativeWindow,
) -> Result<GpuContext, AndroidSurfaceError> {
    log::warn!("[gpu-device] the adapter does not draw into the window; choosing one that does");
    invalidate_shared_gpu(&unfit.device);
    acquire(configured, Some(window))
}

// The GPU opened under the key `configured`: OpenGL ES where Vulkan has no adapter.
fn acquire(
    configured: AndroidGpuBackend,
    window: Option<&NativeWindow>,
) -> Result<GpuContext, AndroidSurfaceError> {
    let backend = resolve_backend(configured);
    SHARED_GPU.acquire(backend, || match open(backend, window) {
        Err(AndroidSurfaceError::RequestAdapter(error))
            if backend != AndroidGpuBackend::OpenGlEs =>
        {
            log::warn!("No compatible Vulkan adapter ({error}); retrying with a fresh GL instance");
            open(AndroidGpuBackend::OpenGlEs, window)
        }
        opened => opened,
    })
}

fn open(
    backend: AndroidGpuBackend,
    window: Option<&NativeWindow>,
) -> Result<GpuContext, AndroidSurfaceError> {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = backend.wgpu_backends();
    descriptor.flags = wgpu::InstanceFlags::empty();
    let instance = wgpu::Instance::new(descriptor);
    let surface = window
        .map(|window| create_android_wgpu_surface(&instance, window.clone()))
        .transpose()?;
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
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
    Ok(GpuContext {
        instance,
        adapter,
        device: Arc::new(device),
        queue: Arc::new(queue),
    })
}

// Clears the process-wide Android GPU only when it still references `lost`.
pub(crate) fn invalidate_shared_gpu(lost: &Arc<wgpu::Device>) {
    SHARED_GPU.invalidate(lost);
}
