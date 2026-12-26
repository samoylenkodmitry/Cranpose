// The renderer, its device and its surface as windows come, change and go.

use std::sync::Arc;

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::{DeviceLostHandler, WgpuRenderer};
use cranpose_ui::Size;
use ndk::native_window::NativeWindow;

use super::{
    GpuResources, get_display_density,
    gpu_setup::{AndroidGpuSetup, WindowSurface, create_android_gpu_resources},
    set_android_ime_density, update_android_shell_geometry,
};
use crate::{
    android::{
        device, finish,
        frame_driver::AndroidFrameDriver,
        frame_telemetry, present_credit, services,
        shell_creation::{self, ShellInputs, share_gpu_context},
        surface::AndroidSurfaceError,
    },
    gpu_loss::{DrainedPresent, LossDrill, LossSignal, RecoveryStep},
    wgpu_surface::present_initial_placeholder_frame,
};

fn init_gpu_threaded_for_android(
    renderer: &mut WgpuRenderer,
    resources: &GpuResources,
    frame_driver: &AndroidFrameDriver,
) -> Result<(), AndroidSurfaceError> {
    renderer
        .init_gpu_threaded(
            resources.gpu_target(),
            Arc::new(frame_driver.frame_waker()),
            Some(Arc::new(frame_telemetry::monotonic_nanos)),
            frame_driver.present_reports().of(&resources.gpu.device),
        )
        .map_err(|error| AndroidSurfaceError::PresentRuntime(format!("{error:?}")))
}

// The window rendering starts on, its size in pixels and the display's
// density.
#[derive(Clone)]
pub(super) struct WindowTarget {
    pub(super) window: NativeWindow,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) density: f32,
}

// Opens a new device when the one in use was lost, on the window the old
// one drew to, and hands it to the renderer: the composition, its state and
// its input stay. When devices keep getting lost, the activity finishes.
pub(super) fn recover_lost_device<F>(
    app: &android_activity::AndroidApp,
    (device_loss, device_loss_drill, drained): (
        &mut LossSignal,
        &mut LossDrill,
        Option<&present_credit::PresentedFrame>,
    ),
    (gpu_resources, app_shell): (
        &mut Option<GpuResources>,
        &mut Option<AppShell<WgpuRenderer>>,
    ),
    inputs: &ShellInputs<'_, F>,
) where
    F: FnMut() + 'static,
{
    let drained = device_loss_drill.note_drained(DrainedPresent::of(drained));
    match device_loss.begin_recovery(drained) {
        RecoveryStep::Healthy => return,
        RecoveryStep::Exhausted => {
            let driver = gpu_resources
                .as_ref()
                .map(|lost| lost.gpu.adapter.get_info());
            log::error!("[gpu-device] the device keeps getting lost; finishing: {driver:?}");
            finish::finish_activity(app);
            return;
        }
        RecoveryStep::Recover => {}
    }
    // Without a window the next one opens a device of its own.
    let Some(mut lost) = gpu_resources.take() else {
        if let Some(gpu) = inputs.early.take_opened().gpu {
            device::invalidate_shared_gpu(&gpu.device);
        }
        return;
    };
    lost.surface = None;
    if let Some(shell) = app_shell.as_mut() {
        shell.renderer().drain_present_returns();
    }
    device::invalidate_shared_gpu(&lost.gpu.device);
    let Some(window) = lost.native_window.clone() else {
        return;
    };
    let density = get_display_density(app);
    let window = WindowTarget {
        window,
        width: lost.config.width,
        height: lost.config.height,
        density,
    };
    match initialize_android_rendering(
        None,
        app_shell,
        inputs,
        window,
        &device_loss.handler(services::wake_native_loop),
    ) {
        Ok((resources, _)) => {
            log::warn!("[gpu-device] opened a new device after the last one was lost");
            *gpu_resources = Some(resources);
        }
        Err(error) => {
            log::error!("[gpu-device] no new device after a loss: {error}");
            if error.may_open_later() {
                // The next pass of the loop tries again; each try counts.
                *gpu_resources = Some(lost);
                device_loss.report_loss();
                services::wake_native_loop();
            }
        }
    }
}

pub(super) fn drop_android_surface(
    gpu_resources: &mut Option<GpuResources>,
    app_shell: &mut Option<AppShell<WgpuRenderer>>,
) {
    match (gpu_resources.as_mut(), app_shell.as_mut()) {
        (Some(resources), Some(shell)) => {
            // The thread uses the window for nothing once this returns: the
            // surface it may still hold keeps the window until it lets the
            // surface go.
            if let Some(thread) = shell.renderer().present_thread() {
                thread.drop_surface();
            }
            resources.surface = None;
            resources.native_window = None;
            resources.surface_dirty = true;
        }
        _ => {
            *gpu_resources = None;
        }
    }
}

/// Gives the present thread the window's new surface, or the new size of
/// the one it has. Frames published afterwards queue behind it.
fn hand_surface_to_present_thread(renderer: &mut WgpuRenderer, setup: &mut AndroidGpuSetup) {
    if let Some(thread) = renderer.present_thread() {
        let config = setup.resources.config.clone();
        match std::mem::replace(&mut setup.surface, WindowSurface::Kept) {
            WindowSurface::Kept => thread.configure(config),
            WindowSurface::New(surface) => thread.replace_surface(surface, config),
            WindowSurface::Shown(surface) => thread.adopt_surface(surface, config),
        };
    }
    setup.resources.surface_dirty = true;
}

pub(super) fn initialize_android_rendering<F>(
    existing_resources: Option<GpuResources>,
    app_shell: &mut Option<AppShell<WgpuRenderer>>,
    inputs: &ShellInputs<'_, F>,
    window: WindowTarget,
    device_lost: &DeviceLostHandler,
) -> Result<(GpuResources, Option<Size>), AndroidSurfaceError>
where
    F: FnMut() + 'static,
{
    let (frame_driver, present_thread) = (inputs.frame_driver, inputs.present_thread);
    let configured = inputs.settings.android_gpu_backend;
    let (width, height, density) = (window.width, window.height, window.density);
    let renderer = app_shell.as_mut().map(AppShell::renderer);
    let mut setup = create_android_gpu_resources(
        configured,
        existing_resources,
        (renderer, inputs.early.take_opened()),
        window.window,
        (width, height),
    )?;
    share_gpu_context(inputs.gpu, &setup.resources.gpu, app_shell.as_mut());

    let mut surface_handed = false;
    if app_shell.is_none() {
        let mut renderer = shell_creation::renderer(inputs, device_lost);
        if present_thread {
            init_gpu_threaded_for_android(&mut renderer, &setup.resources, frame_driver)?;
            // The present thread sets the surface up while the first frame
            // composes.
            hand_surface_to_present_thread(&mut renderer, &mut setup);
            surface_handed = true;
        } else {
            renderer.init_gpu(setup.resources.gpu_target());
        }

        let shell = shell_creation::create(renderer, inputs, width, height, density);

        *app_shell = Some(shell);
        log::info!("App shell created");
    } else if setup.renderer_needs_init {
        if let Some(shell) = app_shell {
            shell
                .renderer()
                .set_device_lost_handler(Arc::clone(device_lost));
            if present_thread {
                init_gpu_threaded_for_android(shell.renderer(), &setup.resources, frame_driver)?;
            } else {
                shell.renderer().init_gpu(setup.resources.gpu_target());
            }
            log::info!("Renderer reinitialized with new Android GPU pipeline resources");
        }
    } else {
        log::debug!("Reused Android WGPU device and renderer resources for surface update");
    }

    if present_thread {
        if let Some(shell) = app_shell.as_mut() {
            if !surface_handed {
                hand_surface_to_present_thread(shell.renderer(), &mut setup);
            }
            shell.mark_dirty();
        }
    } else {
        match setup.surface {
            WindowSurface::New(surface) | WindowSurface::Shown(surface) => {
                surface.configure(&setup.resources.gpu.device, &setup.resources.config);
                present_initial_placeholder_frame(
                    &surface,
                    &setup.resources.gpu.device,
                    &setup.resources.gpu.queue,
                    setup.resources.surface_format,
                    "android initial present",
                );
                setup.resources.surface = Some(surface);
            }
            WindowSurface::Kept => {
                if let Some(surface) = setup.resources.surface.as_ref() {
                    surface.configure(&setup.resources.gpu.device, &setup.resources.config);
                }
            }
        }

        if let Some(shell) = app_shell.as_mut() {
            setup.resources.surface_dirty = true;
            shell.mark_dirty();
        }
    }

    if let Some(shell) = app_shell {
        shell.set_density(density);
        set_android_ime_density(density);
    }

    let actual_size = app_shell.as_mut().and_then(|shell| {
        shell.set_buffer_size(width, height);
        update_android_shell_geometry(shell, density, inputs.host_window_registry)
    });

    Ok((setup.resources, actual_size))
}

/// Sizes the surface to the window's `width` x `height`. Android reports a
/// resize after every surface it creates, at the size the surface was just
/// set up with; a size the surface already has needs nothing.
pub(super) fn resize_android_surface(
    resources: &mut GpuResources,
    shell: &mut AppShell<WgpuRenderer>,
    width: u32,
    height: u32,
) {
    if (resources.config.width, resources.config.height) == (width, height) {
        return;
    }
    resources.config.width = width;
    resources.config.height = height;
    if let Some(surface) = resources.surface.as_ref() {
        surface.configure(&resources.gpu.device, &resources.config);
        return;
    }
    if let Some(thread) = shell.renderer().present_thread() {
        thread.configure(resources.config.clone());
    }
    resources.surface_dirty = true;
}

pub(super) fn apply_initialized_android_rendering(
    gpu_resources: &mut Option<GpuResources>,
    current_host_window_size: &mut Size,
    resources: GpuResources,
    actual_size: Option<Size>,
) {
    if let Some(actual_size) = actual_size {
        *current_host_window_size = actual_size;
    }
    *gpu_resources = Some(resources);
}
