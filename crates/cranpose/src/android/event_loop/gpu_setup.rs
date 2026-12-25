use std::time::Duration;

use cranpose_render_wgpu::WgpuRenderer;
use ndk::native_window::NativeWindow;

use super::{GpuResources, create_android_surface_config};
use crate::{
    GpuContext,
    android::{
        device,
        early_composition::{EXPECTED_FORMAT, Opened, OpenedSurface},
        surface::{AndroidSurfaceError, create_android_wgpu_surface},
    },
    app_launcher::AndroidGpuBackend,
    surface_format::display_surface_view_format,
};

pub(super) struct AndroidGpuSetup {
    pub(super) resources: GpuResources,
    pub(super) surface: WindowSurface,
    pub(super) renderer_needs_init: bool,
}

pub(super) enum WindowSurface {
    // Whoever draws the frames has it.
    Kept,
    New(wgpu::Surface<'static>),
    // It is configured and shows the background.
    Shown(wgpu::Surface<'static>),
}

// How long the open of a new device waits for the surface of the last one. A
// present thread that draws a frame drops it after that frame; one that hangs
// in a lost driver never does.
const WINDOW_RELEASE_LIMIT: Duration = Duration::from_millis(500);

// Sets `native_window` up to be drawn into: on the device of `existing` while that is valid, or
// else on the process's device. `opened` holds what opened for the window while `renderer`
// composed for it.
pub(super) fn create_android_gpu_resources(
    configured: AndroidGpuBackend,
    existing: Option<GpuResources>,
    (renderer, opened): (Option<&mut WgpuRenderer>, Opened),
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
                surface: WindowSurface::Kept,
                renderer_needs_init: false,
            });
        }
        existing => existing,
    };
    let (gpu, known_format) = window_device(configured, existing, renderer, opened.gpu)?;
    let opened = opened
        .surface
        .filter(|opened| opened.gpu == gpu && opened.window == native_window);
    let (gpu, known_format, surface, config) = if let Some(opened) = opened {
        let (surface, config) = sized(opened, width, height);
        (gpu, known_format, surface, config)
    } else {
        let (gpu, known_format, (surface, config)) =
            match window_surface(&gpu, &native_window, width, height) {
                Err(AndroidSurfaceError::NoSurfaceFormat) => {
                    let gpu = device::shared_gpu_for_window(configured, &gpu, &native_window)?;
                    let surface = window_surface(&gpu, &native_window, width, height)?;
                    (gpu, None, surface)
                }
                surface => (gpu, known_format, surface?),
            };
        (gpu, known_format, WindowSurface::New(surface), config)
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
        surface,
        renderer_needs_init: known_format != Some(surface_format),
    })
}

// The device to draw a window on, and the format for which `renderer` is set up
// there. `ahead` is the device that a composition ahead of the window opened.
fn window_device(
    configured: AndroidGpuBackend,
    existing: Option<GpuResources>,
    renderer: Option<&mut WgpuRenderer>,
    ahead: Option<GpuContext>,
) -> Result<(GpuContext, Option<wgpu::TextureFormat>), AndroidSurfaceError> {
    if let Some(resources) = existing {
        return Ok((resources.gpu, Some(resources.surface_format)));
    }
    if ahead.is_none()
        && let Some(renderer) = renderer
    {
        // A window takes one surface at a time, and the present thread of the
        // last device may still hold the one on this window.
        if let Some(thread) = renderer.present_thread() {
            thread.free_window(WINDOW_RELEASE_LIMIT)?;
        }
        // The next device gets the memory that the last one held.
        renderer.release_gpu();
    }
    let gpu = device::shared_gpu(configured)?;
    let known_format = (ahead.as_ref() == Some(&gpu)).then_some(EXPECTED_FORMAT);
    Ok((gpu, known_format))
}

// The surface that `opened` holds, for a window of `width` x `height`.
fn sized(
    opened: OpenedSurface,
    width: u32,
    height: u32,
) -> (WindowSurface, wgpu::SurfaceConfiguration) {
    let mut config = opened.config;
    if (config.width, config.height) == (width, height) {
        return (WindowSurface::Shown(opened.surface), config);
    }
    (config.width, config.height) = (width, height);
    (WindowSurface::New(opened.surface), config)
}

pub(in crate::android) fn window_surface(
    gpu: &GpuContext,
    native_window: &NativeWindow,
    width: u32,
    height: u32,
) -> Result<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration), AndroidSurfaceError> {
    let surface = create_android_wgpu_surface(&gpu.instance, native_window.clone())?;
    let config = create_android_surface_config(&surface, &gpu.adapter, width, height)?;
    Ok((surface, config))
}
