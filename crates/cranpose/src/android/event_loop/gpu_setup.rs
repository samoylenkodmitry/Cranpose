use std::time::Duration;

use cranpose_render_wgpu::WgpuRenderer;
use ndk::native_window::NativeWindow;

use super::{GpuResources, create_android_surface_config};
use crate::{
    GpuContext,
    android::{
        device,
        surface::{AndroidSurfaceError, create_android_wgpu_surface},
    },
    app_launcher::AndroidGpuBackend,
    surface_format::display_surface_view_format,
};

pub(super) struct AndroidGpuSetup {
    pub(super) resources: GpuResources,
    pub(super) surface: Option<wgpu::Surface<'static>>,
    pub(super) renderer_needs_init: bool,
}

// How long the open of a new device waits for the surface of the last one. A
// present thread that draws a frame drops it after that frame; one that hangs
// in a lost driver never does.
const WINDOW_RELEASE_LIMIT: Duration = Duration::from_millis(500);

// Sets `native_window` up to be drawn into: on the device of `existing` while that is valid, or
// else on the process's device.
pub(super) fn create_android_gpu_resources(
    configured: AndroidGpuBackend,
    existing: Option<GpuResources>,
    renderer: Option<&mut WgpuRenderer>,
    native_window: NativeWindow,
    (width, height): (u32, u32),
) -> Result<AndroidGpuSetup, AndroidSurfaceError> {
    let existing = match existing {
        Some(lost) if !lost.gpu.device.is_valid() => {
            device::invalidate_shared_gpu(&lost.gpu.device);
            None
        }
        Some(mut resources) if resources.draws_into(&native_window) => {
            resources.config.width = width;
            resources.config.height = height;
            return Ok(AndroidGpuSetup {
                resources,
                surface: None,
                renderer_needs_init: false,
            });
        }
        existing => existing,
    };
    // The format for which the renderer is set up on `gpu`.
    let (gpu, known_format) = match existing {
        Some(resources) => (resources.gpu, Some(resources.surface_format)),
        None => {
            if let Some(renderer) = renderer {
                // A window takes one surface at a time, and the present thread
                // of the last device may still hold the one on this window.
                if let Some(thread) = renderer.present_thread() {
                    thread.free_window(WINDOW_RELEASE_LIMIT)?;
                }
                // The next device gets the memory that the last one held.
                renderer.release_gpu();
            }
            (device::shared_gpu(configured)?, None)
        }
    };
    let (gpu, known_format, (surface, config)) =
        match window_surface(&gpu, &native_window, width, height) {
            Err(AndroidSurfaceError::NoSurfaceFormat) => {
                let gpu = device::shared_gpu_for_window(configured, &gpu, &native_window)?;
                let surface = window_surface(&gpu, &native_window, width, height)?;
                (gpu, None, surface)
            }
            surface => (gpu, known_format, surface?),
        };
    let surface_format = display_surface_view_format(config.format);

    Ok(AndroidGpuSetup {
        resources: GpuResources {
            surface: None,
            native_window: Some(native_window),
            gpu,
            surface_format,
            config,
            surface_dirty: true,
        },
        surface: Some(surface),
        renderer_needs_init: known_format != Some(surface_format),
    })
}

fn window_surface(
    gpu: &GpuContext,
    native_window: &NativeWindow,
    width: u32,
    height: u32,
) -> Result<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration), AndroidSurfaceError> {
    let surface = create_android_wgpu_surface(&gpu.instance, native_window.clone())?;
    let config = create_android_surface_config(&surface, &gpu.adapter, width, height)?;
    Ok((surface, config))
}
