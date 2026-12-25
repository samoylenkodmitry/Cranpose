// The composition of the first frame ahead of the window.
//
// Android resumes an activity 20 to 100 ms before it gives it a window, and
// the device and the swapchain open for as long. The loop composes meanwhile,
// for the size that the window will have, as Compose does right after the
// resume. The activity holds the window back until the composition ends
// (`CranposeFirstComposition`) and hands its surface to `open_surface_on`, so a
// thread of its own opens that beside the composition. The loop then finds the
// frame composed and the surface showing the background.

use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
};

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::{DeviceLostHandler, GpuTarget, WgpuRenderer};
use jni::{jni_sig, jni_str};
use ndk::native_window::NativeWindow;

use super::{
    device,
    event_loop::{get_display_density, window_surface},
    frame_telemetry,
    jni::{clear_pending_android_jni_exception, with_android_activity_env},
    services,
    shell_creation::{self, ShellInputs},
};
use crate::{
    GpuContext,
    app_launcher::{AndroidGpuBackend, AndroidOverlayWindowOptions},
    frame_pacer::FrameStartMode,
    wgpu_surface::present_initial_placeholder_frame,
};

// The format of most Android windows. The renderer starts again for a window
// of another one.
pub(super) const EXPECTED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

// Takes the activity's window to the thread that opens its surface, from the
// start of a composition to its end.
static WINDOW: Mutex<Option<Sender<NativeWindow>>> = Mutex::new(None);

fn set_window_sender(sender: Option<Sender<NativeWindow>>) {
    *WINDOW.lock().unwrap_or_else(PoisonError::into_inner) = sender;
}

// Opens the surface of `window` on a thread of its own, if the loop composes
// ahead of the window.
pub(super) fn open_surface_on(window: NativeWindow) {
    let sender = WINDOW.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(sender) = sender
        && sender.send(window).is_err()
    {
        log::debug!("[early-composition] no thread to open the surface");
    }
}

// A surface on `window` that shows the default background, of `config`.
pub(super) struct OpenedSurface {
    pub(super) window: NativeWindow,
    pub(super) gpu: GpuContext,
    pub(super) surface: wgpu::Surface<'static>,
    pub(super) config: wgpu::SurfaceConfiguration,
}

impl OpenedSurface {
    fn on(window: NativeWindow, configured: AndroidGpuBackend) -> Option<Self> {
        let size = (window.width() as u32, window.height() as u32);
        let gpu = device::shared_gpu(configured).ok()?;
        let (surface, config) = window_surface(&gpu, &window, size.0, size.1).ok()?;
        surface.configure(&gpu.device, &config);
        present_initial_placeholder_frame(
            &surface,
            &gpu.device,
            &gpu.queue,
            config.format,
            "android initial present",
        );
        Some(Self {
            window,
            gpu,
            surface,
            config,
        })
    }
}

// What opened beside the composition: the device that the renderer draws on
// and the surface, where each did.
#[derive(Default)]
pub(super) struct Opened {
    pub(super) gpu: Option<GpuContext>,
    pub(super) surface: Option<OpenedSurface>,
}

struct Opening {
    gpu: Receiver<GpuContext>,
    surface: Option<JoinHandle<Option<OpenedSurface>>>,
}

#[derive(Default)]
pub(super) struct EarlyComposition {
    due: Cell<bool>,
    opening: RefCell<Option<Opening>>,
}

impl EarlyComposition {
    // The activity resumed, and its window comes next, unless the app draws into
    // an overlay.
    pub(super) fn resumed(&self, overlay: Option<&AndroidOverlayWindowOptions>) {
        self.due.set(overlay.is_none());
    }

    // What the last composition ahead of the window opened, once. Waits for it.
    pub(super) fn take_opened(&self) -> Opened {
        let Some(opening) = self.opening.take() else {
            return Opened::default();
        };
        Opened {
            gpu: opening.gpu.recv().ok(),
            surface: opening.surface.and_then(|thread| thread.join().ok()?),
        }
    }

    // Composes the first frame, once after each resume that has one due.
    pub(super) fn compose<F: FnMut() + 'static>(
        &self,
        app_shell: &mut Option<AppShell<WgpuRenderer>>,
        inputs: &ShellInputs<'_, F>,
        device_lost: &DeviceLostHandler,
        mode: &mut FrameStartMode,
    ) {
        if !self.due.replace(false) || !inputs.present_thread || app_shell.is_some() {
            return;
        }
        let (width, height) = match Beginning::ask(inputs.app) {
            Beginning::Now { width, height } => (width, height),
            Beginning::LoopAwaited => {
                self.due.set(true);
                services::wake_native_loop();
                return;
            }
            Beginning::Never => return,
        };
        let _held_calls = HeldCalls { app: inputs.app };
        let configured = inputs.settings.android_gpu_backend;
        let surface = open_next_window(configured);
        let mut renderer = shell_creation::renderer(inputs, device_lost);
        let (opened, gpu) = channel();
        let reports = inputs.frame_driver.present_reports();
        let started = renderer.init_gpu_threaded_ahead(
            move || {
                let gpu = device::shared_gpu(configured)
                    .inspect_err(|error| log::warn!("[early-composition] no device: {error}"))
                    .ok()?;
                let target = GpuTarget::on_adapter(
                    &gpu.adapter,
                    Arc::clone(&gpu.device),
                    Arc::clone(&gpu.queue),
                    EXPECTED_FORMAT,
                );
                let observer = reports.of(&gpu.device);
                opened.send(gpu).ok()?;
                Some((target, observer))
            },
            Arc::new(inputs.frame_driver.frame_waker()),
            Some(Arc::new(frame_telemetry::monotonic_nanos)),
        );
        self.opening.replace(Some(Opening { gpu, surface }));
        if let Err(error) = started {
            log::warn!("[early-composition] {error:?}");
            return;
        }
        let density = get_display_density(inputs.app);
        *app_shell = Some(shell_creation::create(
            renderer, inputs, width, height, density,
        ));
        *mode = FrameStartMode::Initial;
        log::info!("Composed for a window of {width}x{height} px at {density:.2}x density");
    }
}

// The thread that opens the surface of the window that comes before the
// composition ends.
fn open_next_window(configured: AndroidGpuBackend) -> Option<JoinHandle<Option<OpenedSurface>>> {
    let (sender, window) = channel();
    set_window_sender(Some(sender));
    std::thread::Builder::new()
        .name("cranpose-surface-open".to_owned())
        .spawn(move || OpenedSurface::on(window.recv().ok()?, configured))
        .inspect_err(|error| log::warn!("[early-composition] no thread: {error}"))
        .ok()
}

// What the activity answers to a composition ahead of its window.
enum Beginning {
    // It holds the window back from now on, whose size it expects to be this.
    Now { width: u32, height: u32 },
    // It waits for the loop to take something.
    LoopAwaited,
    Never,
}

impl Beginning {
    fn ask(app: &android_activity::AndroidApp) -> Self {
        let answer = with_android_activity_env(app, |env, activity| {
            env.call_method(
                &activity,
                jni_str!("cranposeBeginFirstComposition"),
                jni_sig!("()J"),
                &[],
            )
            .and_then(jni::JValueOwned::j)
            .map_err(|error| {
                clear_pending_android_jni_exception(env);
                error.to_string()
            })
        });
        match answer {
            Ok(-1) => Self::LoopAwaited,
            Ok(size) if size > 0 => Self::Now {
                width: (size >> 32) as u32,
                height: size as u32,
            },
            Ok(_) => Self::Never,
            Err(error) => {
                log::warn!("[early-composition] the activity takes none: {error}");
                Self::Never
            }
        }
    }
}

// Ends the composition for the activity, which then hands over the window that
// it held back.
struct HeldCalls<'a> {
    app: &'a android_activity::AndroidApp,
}

impl Drop for HeldCalls<'_> {
    fn drop(&mut self) {
        let ended = with_android_activity_env(self.app, |env, activity| {
            env.call_method(
                &activity,
                jni_str!("cranposeEndFirstComposition"),
                jni_sig!("()V"),
                &[],
            )
            .map(|_| ())
            .map_err(|error| {
                clear_pending_android_jni_exception(env);
                error.to_string()
            })
        });
        if let Err(error) = ended {
            log::error!("[early-composition] the activity still holds its window: {error}");
        }
        set_window_sender(None);
    }
}
