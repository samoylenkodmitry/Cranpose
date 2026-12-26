use std::{cell::RefCell, num::NonZeroU32, rc::Rc, sync::Arc, time::Duration};

use cranpose_app_shell::{AppShell, DisplayScale, default_root_key};
use cranpose_render_wgpu::{DeviceLostHandler, FreshFillLimit, WgpuRenderer};
use cranpose_ui::text::AdvanceRounding;

use super::{
    early_composition::EarlyComposition,
    event_loop::{GpuResources, android_platform_env},
    frame_driver::AndroidFrameDriver,
};
use crate::{
    android_host_window::AndroidHostWindowRegistry,
    app_launcher::AppSettings,
    frame_pacer::{FramePacer, FrameStartMode},
    gpu_context::GpuContextSlot,
};

// Allows a full screen of cached or warmed offscreen shader layers to batch
// into a single atlas pass on Android GPUs without frame-by-frame popping,
// while `FillBudget::compile_deferral` caps cold uncompiled shader builds at
// 4 per span so heavy ray-marched compiles never stall the Vulkan driver or
// trip Adreno's KGSL watchdog.
pub(super) const ANDROID_FRESH_FILL_LIMIT: Option<FreshFillLimit> = Some(FreshFillLimit {
    fills: NonZeroU32::new(128).unwrap(),
    span: Duration::from_millis(200),
    idle_bytes: 48 * 1024 * 1024,
});

// What an app shell on Android is built from: the app, its content, the GPU
// context that the content reads, the app's settings, the frame driver, the
// registry of host windows, whether frames present on their own thread and
// what the composition ahead of the window opened.
pub(super) struct ShellInputs<'a, F> {
    pub(super) app: &'a android_activity::AndroidApp,
    pub(super) content: &'a Rc<RefCell<F>>,
    pub(super) gpu: &'a GpuContextSlot,
    pub(super) settings: &'a AppSettings,
    pub(super) frame_driver: &'a AndroidFrameDriver,
    pub(super) host_window_registry: &'a Rc<AndroidHostWindowRegistry>,
    pub(super) present_thread: bool,
    pub(super) early: &'a EarlyComposition,
}

// A renderer of the app's fonts that has no device yet.
pub(super) fn renderer<F>(
    inputs: &ShellInputs<'_, F>,
    device_lost: &DeviceLostHandler,
) -> WgpuRenderer {
    let fonts = inputs.settings.resolve_fonts();
    let mut renderer = crate::gpu_memory_budget::apply(WgpuRenderer::with_text_fonts(fonts));
    renderer.set_device_lost_handler(Arc::clone(device_lost));
    renderer
}

pub(super) fn create<F: FnMut() + 'static>(
    renderer: WgpuRenderer,
    inputs: &ShellInputs<'_, F>,
    width: u32,
    height: u32,
    density: f32,
) -> AppShell<WgpuRenderer> {
    let content_clone = Rc::clone(inputs.content);
    let mut content = crate::gpu_context::provide_gpu_context_slot(inputs.gpu.clone(), move || {
        content_clone.borrow_mut()();
    });
    let density = density.max(f32::EPSILON);
    let platform_env = android_platform_env();
    // The frame loop runs idle prefetch passes while it waits for a frame
    // (`prefetch_while_waiting`): a lazy list leaves them the items
    // beyond its viewport that its scroll does not soon reach.
    cranpose_ui::set_idle_prefetch_passes(true);
    let initial_font_scale = super::font_scale::font_scale_curve();
    cranpose_services::set_platform_accessibility_options(super::accessibility::system_options());
    let mut shell = crate::android_host_window::with_android_host_window_registry(
        inputs.host_window_registry,
        || {
            AppShell::new_with_display_scale(
                renderer,
                default_root_key(),
                move || {
                    platform_env.compose_root(&mut content);
                },
                (width, height),
                (width as f32 / density, height as f32 / density),
                DisplayScale::with_curve(density, initial_font_scale)
                    .with_static_text_advances(static_text_advances(inputs.app)),
            )
        },
    );
    shell.set_semantics_enabled(true);
    shell
        .renderer()
        .set_fresh_fill_limit(ANDROID_FRESH_FILL_LIMIT);
    inputs.settings.developer_tools.install(&mut shell);
    shell.set_safe_area(android_platform_env().safe_area());
    let tv =
        android_platform_env().configuration().ui_mode_type == cranpose_ui::UiModeType::Television;
    shell.set_dpad_navigation(tv);
    shell.set_frame_waker(inputs.frame_driver.frame_waker());
    shell
}

// What Android rounds in the text of a `TextView` and of Compose's
// `TextMotion.Static`: Minikin takes whole-pixel advances from the font, and
// up to Android 10 rounds the letter spacing too.
fn static_text_advances(app: &android_activity::AndroidApp) -> AdvanceRounding {
    const ANDROID_10: i32 = 29;
    // `AndroidApp::sdk_version` links a system call that Android 8 brought,
    // so an app for older devices does not link.
    let api = app.config().sdk_version();
    let rounding = if api <= ANDROID_10 {
        AdvanceRounding::GlyphsAndSpacing
    } else {
        AdvanceRounding::Glyphs
    };
    log::info!("[android-text] API {api}: static text rounds {rounding:?}");
    rounding
}

// Gives the composition the device in use, so a replaced device reaches it, and has a shell that
// exists draw its content again with it.
pub(super) fn share_gpu_context(
    shared: &GpuContextSlot,
    gpu: &crate::GpuContext,
    shell: Option<&mut AppShell<WgpuRenderer>>,
) {
    if shared.set(gpu.clone())
        && let Some(shell) = shell
    {
        shell.request_root_render();
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum AndroidPresentResult {
    Presented,
    Skipped,
}

impl FrameStartMode {
    pub(super) fn surface_dirty(self, resources: &GpuResources) -> bool {
        resources.surface_dirty || self == Self::Initial
    }
}

pub(super) fn note_initial_shell_created(
    shell_existed: Option<()>,
    current_shell: Option<&AppShell<WgpuRenderer>>,
    mode: &mut FrameStartMode,
) {
    if shell_existed.is_none() && current_shell.is_some() {
        *mode = FrameStartMode::Initial;
    }
}

fn dispatch_vsync_if_ready(
    resources: &GpuResources,
    shell: &mut AppShell<WgpuRenderer>,
    registry: &Rc<AndroidHostWindowRegistry>,
    (driver, pacer): (&AndroidFrameDriver, &FramePacer),
    mode: FrameStartMode,
) {
    if resources.has_surface() && mode == FrameStartMode::Regular {
        crate::android_host_window::with_android_host_window_registry(registry, || {
            driver.dispatch_vsync(shell, pacer);
        });
    }
}

pub(super) fn update_shell_frame(
    shell: &mut AppShell<WgpuRenderer>,
    mode: FrameStartMode,
) -> cranpose_app_shell::FrameUpdateResult {
    match mode {
        FrameStartMode::Initial => shell.settle_initial_frame(),
        FrameStartMode::Regular => shell.update_without_frame(),
    }
}

pub(super) fn finish_initial_present(
    result: AndroidPresentResult,
    mode: &mut FrameStartMode,
    (driver, pacer): (&AndroidFrameDriver, &FramePacer),
    shell: &AppShell<WgpuRenderer>,
) {
    if result == AndroidPresentResult::Presented && *mode == FrameStartMode::Initial {
        *mode = FrameStartMode::Regular;
        driver.schedule_frame(shell, pacer, *mode);
    }
}

pub(super) fn begin_android_frame(
    resources: &GpuResources,
    shell: &mut AppShell<WgpuRenderer>,
    registry: &Rc<AndroidHostWindowRegistry>,
    driver: &AndroidFrameDriver,
    pacer: &mut FramePacer,
    mode: FrameStartMode,
) -> (bool, bool) {
    dispatch_vsync_if_ready(resources, shell, registry, (driver, pacer), mode);
    let (starts, waits) = start_pending_frame(resources, shell, pacer, mode);
    if starts && mode == FrameStartMode::Regular {
        crate::android_host_window::with_android_host_window_registry(registry, || {
            driver.tick_started_frame(shell, pacer);
        });
    }
    (starts, waits)
}

fn start_pending_frame(
    resources: &GpuResources,
    shell: &mut AppShell<WgpuRenderer>,
    pacer: &mut FramePacer,
    mode: FrameStartMode,
) -> (bool, bool) {
    let on_screen = resources.has_surface();
    let surface_dirty = resources.surface_dirty || mode == FrameStartMode::Initial;
    // A frame for the renderer alone may find nothing to draw. An unpaced loop
    // would start the next one at once.
    if surface_dirty || shell.has_stale_content() {
        pacer.note_visual_work();
    }
    let frame_due = on_screen
        && (surface_dirty || shell.needs_update_without_frame())
        && shell.renderer().has_frame_credit();
    let frame_starts = frame_due
        && pacer.begin_frame(
            super::frame_telemetry::monotonic_nanos(),
            super::vsync::last_vsync_ns(),
            super::frame_driver::vsync_period_ns(),
        );
    (frame_starts, frame_due && !frame_starts)
}

// Hands the frame over. It draws the whole surface, so the surface owes nothing
// from then on, unless the frame comes back refused.
pub(super) fn publish_to_present_thread(
    (resources, shell): (&mut GpuResources, &mut AppShell<WgpuRenderer>),
    frame_pacer: &mut FramePacer,
    frame_telemetry: &mut super::frame_telemetry::AndroidFrameTelemetry,
    frame_timings: &mut super::frame_telemetry::FrameTimings,
    pending_present_timings: &mut Vec<(u64, super::frame_telemetry::FrameTimings)>,
) -> AndroidPresentResult {
    let (width, height) = shell.buffer_size();
    match shell.renderer().publish_frame(width, height) {
        cranpose_render_wgpu::PublishOutcome::Published => {
            resources.surface_dirty = false;
            frame_timings.handed_off_ns = super::frame_telemetry::monotonic_nanos();
            pending_present_timings
                .push((shell.renderer().last_published_frame_id(), *frame_timings));
            AndroidPresentResult::Presented
        }
        cranpose_render_wgpu::PublishOutcome::NoGraph
        | cranpose_render_wgpu::PublishOutcome::NoCredit => {
            note_empty_frame(frame_pacer, frame_telemetry);
            AndroidPresentResult::Skipped
        }
    }
}

// Notes a frame that left the screen as it was.
pub(super) fn note_empty_frame(
    pacer: &mut FramePacer,
    telemetry: &mut super::frame_telemetry::AndroidFrameTelemetry,
) {
    pacer.note_empty_frame(
        super::frame_telemetry::monotonic_nanos(),
        super::vsync::last_vsync_ns(),
        super::frame_driver::vsync_period_ns(),
    );
    telemetry.note_idle_iteration();
}
