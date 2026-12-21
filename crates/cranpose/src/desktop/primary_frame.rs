use std::{
    ops::ControlFlow,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use cranpose_app_shell::{AppShell, FramePacingMode};
use cranpose_render_wgpu::{PresentOutcome, PublishOutcome, WgpuRenderer};
use winit::{event_loop::ActiveEventLoop, window::Window};

use super::{
    App, PrimarySurface, SurfaceFrame, declaration_host_frame_anchor,
    frame_pacing::pace_surface_config,
    headless_requested_viewport, log_desktop_frame_telemetry, native_window_trace_enabled,
    next_frame_anchor, pace_after_empty_redraw,
    present_choice::{FrameDriver, PresentChoice},
    presented_frame_anchor, primary_declaration_host_needs_direct_update,
    primary_present::{PresentHost, PrimaryPresent},
    print_native_window_trace, record_pacing_event, request_redraw_once,
    should_chain_no_vsync_redraw, surface_reconfigure_requires_redraw, window_frame_waker,
};
use crate::{
    desktop::apple_pool,
    wgpu_surface::{SurfaceRenderAction, render_surface_frame, surface_render_action},
};

fn render_primary_output(
    renderer: &mut WgpuRenderer,
    output: &wgpu::SurfaceTexture,
    config: &wgpu::SurfaceConfiguration,
    device: Option<&wgpu::Device>,
    window: &Arc<dyn Window>,
    surface_dirty: &mut bool,
    redraw_pending: &mut bool,
) -> SurfaceRenderAction {
    let result = render_surface_frame(
        renderer,
        output,
        config.format,
        (config.width, config.height),
    );
    let action = surface_render_action(result, device, "primary window");
    match action {
        SurfaceRenderAction::Unchanged => *surface_dirty = false,
        SurfaceRenderAction::Retry => request_redraw_once(window, redraw_pending),
        SurfaceRenderAction::Present | SurfaceRenderAction::WaitForRecovery => {}
    }
    action
}

pub(super) struct PrimaryWaitInputs {
    pub(super) frames_enabled: bool,
    pub(super) frame_needs_frame: bool,
    pub(super) last_frame_start_time: Option<Instant>,
    pub(super) frame_interval: Option<Duration>,
    pub(super) now: Instant,
}

pub(super) struct PrimaryWaitPlan {
    pub(super) needs_redraw: bool,
    pub(super) waiting_for_frame_cap: bool,
    pub(super) frame_cap_deadline: Option<Instant>,
}

pub(super) fn primary_wait_plan(
    app: &AppShell<WgpuRenderer>,
    inputs: &PrimaryWaitInputs,
) -> PrimaryWaitPlan {
    let needs_redraw = inputs.frames_enabled && (inputs.frame_needs_frame || app.frame_owed());
    if needs_redraw {
        log::trace!(
            target: "cranpose::input",
            "about_to_wait needs_redraw={needs_redraw}"
        );
    }
    let next_frame_time = inputs
        .last_frame_start_time
        .and_then(|started_at| inputs.frame_interval.map(|i| started_at + i));
    let waiting_for_frame_cap =
        needs_redraw && next_frame_time.is_some_and(|deadline| deadline > inputs.now);
    PrimaryWaitPlan {
        needs_redraw,
        waiting_for_frame_cap,
        frame_cap_deadline: next_frame_time.filter(|_| waiting_for_frame_cap),
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the primary frame in its module"
)]
impl App {
    pub(super) fn install_primary_frame_waker(
        &self,
        app: &mut AppShell<WgpuRenderer>,
        window: &Arc<dyn Window>,
    ) {
        app.set_frame_waker(window_frame_waker(
            (!self.settings.headless).then(|| Arc::clone(&self.primary_shown)),
            Arc::clone(&self.wakes),
            Arc::clone(window),
            self.event_proxy.clone(),
        ));
    }

    // Who presents the primary window's frames, given its renderer, its GPU
    // and its surface configured as `config`.
    pub(super) fn primary_present(
        &self,
        renderer: &mut WgpuRenderer,
        gpu: &crate::GpuContext,
        surface: wgpu::Surface<'static>,
        config: &wgpu::SurfaceConfiguration,
    ) -> PrimaryPresent {
        let choice = PresentChoice::new(match (self.settings.headless, self.robot.drives()) {
            (true, _) => FrameDriver::Headless,
            (false, true) => FrameDriver::Robot,
            (false, false) => FrameDriver::User,
        });
        let host = PresentHost {
            gpu,
            config,
            proxy: &self.event_proxy,
        };
        PrimaryPresent::new(renderer, surface, choice, &host)
    }

    // What holds a redraw of the primary window back: `None` while its
    // frames are off, else the frame cap's deadline, if any.
    pub(super) fn primary_redraw_inputs(&self) -> (Option<Option<Instant>>, PrimaryUpdateMode) {
        let mode = if self.primary_initial_present_pending {
            PrimaryUpdateMode::Initial
        } else {
            PrimaryUpdateMode::Regular
        };
        (self.primary_redraw_gate(), mode)
    }

    pub(super) fn primary_redraw_gate(&self) -> Option<Option<Instant>> {
        let interval = self.frame_interval();
        self.primary_frames_enabled().then(|| {
            self.last_frame_start_time
                .and_then(|started_at| interval.map(|interval| started_at + interval))
        })
    }

    // Gives the primary window's surface the present mode and frame latency
    // of `mode`.
    pub(super) fn pace_primary_surface(&mut self, mode: FramePacingMode) {
        if let (Some(app), Some(present), Some(config)) =
            (&mut self.app, &mut self.surface, &mut self.surface_config)
            && pace_surface_config(
                config,
                self.surface_caps.as_ref(),
                mode,
                self.vsync_interval,
            )
        {
            present.configure(app.renderer(), config);
        }
    }

    // Takes the next step of a move of the primary window's frames, and asks
    // for a frame once they moved.
    fn step_primary_present(&mut self) {
        let (Some(app), Some(window), Some(config), Some(context)) = (
            self.app.as_mut(),
            self.window.as_ref(),
            self.surface_config.as_ref(),
            self.gpu_context.as_ref(),
        ) else {
            return;
        };
        let host = PresentHost {
            gpu: &context.gpu,
            config,
            proxy: &self.event_proxy,
        };
        if self
            .surface
            .as_mut()
            .is_some_and(|present| present.step(app.renderer(), &host, window))
        {
            self.primary_surface_dirty = true;
            request_redraw_once(window, &mut self.primary_redraw_pending);
        }
    }

    // Takes the primary window's next image, draws the frame into it and
    // presents it. The frame started at `frame_started_at` and its update
    // ended at `after_update`. `Break` when the redraw ends without the
    // work that follows a frame: the surface needs a new configuration,
    // gives no image or the draw failed.
    pub(super) fn present_primary_frame(
        &mut self,
        (frame_started_at, after_update): (Instant, Instant),
        frame_interval: Option<Duration>,
    ) -> ControlFlow<()> {
        apple_pool::drain_after(|| {
            self.present_primary_frame_inner((frame_started_at, after_update), frame_interval)
        })
    }

    fn present_primary_frame_inner(
        &mut self,
        (frame_started_at, after_update): (Instant, Instant),
        frame_interval: Option<Duration>,
    ) -> ControlFlow<()> {
        self.settle_primary_frames();
        let viewport_override = headless_requested_viewport(&self.settings);
        let (Some(app), Some(window), Some(surface), Some(config)) = (
            self.app.as_mut(),
            self.window.as_ref(),
            self.surface.as_mut(),
            self.surface_config.as_mut(),
        ) else {
            return ControlFlow::Break(());
        };
        if let Some(frames) = surface.frames() {
            let size = (config.width, config.height);
            window.pre_present_notify();
            let times = (frame_started_at, after_update, self.frame_inputs.take());
            return match frames.publish(app.renderer(), times, size) {
                PublishOutcome::Published => {
                    self.finish_primary_publish(frame_started_at, frame_interval);
                    ControlFlow::Continue(())
                }
                PublishOutcome::NoGraph | PublishOutcome::NoCredit => ControlFlow::Break(()),
            };
        }
        let mut primary = PrimarySurface {
            window,
            surface,
            config,
            viewport_override,
        };
        self.primary_surface_dirty = true;
        let device = self.gpu_context.as_ref().map(|c| c.gpu.device.as_ref());
        let acquire_started_at = Instant::now();
        let output = match primary.surface.current_texture() {
            SurfaceFrame::Ready(output) => output,
            SurfaceFrame::Reconfigure => {
                if self.device_loss.note_if_device_invalid(device) {
                    return ControlFlow::Break(());
                }
                let size = window.surface_size();
                primary.configure(app, size.width, size.height);
                if surface_reconfigure_requires_redraw(size.width, size.height) {
                    request_redraw_once(window, &mut self.primary_redraw_pending);
                }
                return ControlFlow::Break(());
            }
            SurfaceFrame::Skip => {
                if self.device_loss.note_if_device_invalid(device) {
                    return ControlFlow::Break(());
                }
                // No texture: the window is minimized, occluded or
                // timed out. The next attempt waits a frame
                // interval, as after an empty redraw, or the loop
                // retries at once and spins a core.
                pace_after_empty_redraw(
                    &mut self.last_frame_start_time,
                    &mut self.last_redraw_empty,
                    frame_started_at,
                    false,
                );
                self.robot.note_unpresentable();
                return ControlFlow::Break(());
            }
        };
        let after_acquire = Instant::now();

        let config = &primary.config;
        let action = render_primary_output(
            app.renderer(),
            &output,
            config,
            device,
            window,
            &mut self.primary_surface_dirty,
            &mut self.primary_redraw_pending,
        );
        if action != SurfaceRenderAction::Present {
            if action == SurfaceRenderAction::WaitForRecovery {
                self.device_loss.note_if_device_invalid(device);
            }
            return ControlFlow::Break(());
        }
        let after_render = Instant::now();
        window.pre_present_notify();
        app.renderer().present(output);
        let after_present = Instant::now();
        self.finish_primary_present(
            (frame_started_at, after_update),
            (acquire_started_at, after_acquire),
            (after_render, after_present),
            frame_interval,
        );
        ControlFlow::Continue(())
    }

    fn finish_primary_present(
        &mut self,
        (frame_started_at, after_update): (Instant, Instant),
        (acquire_started_at, after_acquire): (Instant, Instant),
        (after_render, after_present): (Instant, Instant),
        frame_interval: Option<Duration>,
    ) {
        self.primary_surface_dirty = false;
        self.primary_initial_present_pending = false;
        self.primary_frame_shown(
            frame_started_at,
            after_render,
            after_update.duration_since(frame_started_at)
                + after_render.duration_since(after_acquire),
        );
        let (Some(app), Some(window)) = (self.app.as_mut(), self.window.as_ref()) else {
            return;
        };
        log_desktop_frame_telemetry(
            (frame_started_at, self.frame_inputs.take()),
            after_update,
            after_acquire,
            after_render,
            after_present,
            "primary",
        );
        self.last_frame_start_time = Some(presented_frame_anchor(
            next_frame_anchor(self.last_frame_start_time, frame_started_at, frame_interval),
            frame_interval,
            after_acquire.duration_since(acquire_started_at),
        ));
        if !self.robot.drives()
            && should_chain_no_vsync_redraw(frame_interval, app.frame_schedule().needs_frame)
        {
            request_redraw_once(window, &mut self.primary_redraw_pending);
        }
        self.step_primary_present();
    }

    // What follows a frame the present thread took: the frame's start
    // anchors the next one, as a presented frame's does. The surface owes no
    // frame while this one is on its way; what follows its presentation
    // waits for the thread to return it.
    fn finish_primary_publish(
        &mut self,
        frame_started_at: Instant,
        frame_interval: Option<Duration>,
    ) {
        self.primary_surface_dirty = false;
        self.primary_initial_present_pending = false;
        self.last_frame_start_time = Some(next_frame_anchor(
            self.last_frame_start_time,
            frame_started_at,
            frame_interval,
        ));
        self.step_primary_present();
    }

    // What follows a frame that reached the window, drawn on the loop or on
    // the present thread: the frame started at `frame_started_at`, its draw
    // ended at `after_render`, and its update and draw took `work`.
    fn primary_frame_shown(
        &mut self,
        frame_started_at: Instant,
        after_render: Instant,
        work: Duration,
    ) {
        record_pacing_event(|diag| &mut diag.presents);
        if let Some(app) = self.app.as_mut() {
            app.record_presented_frame(frame_started_at, after_render);
        }
        #[cfg(target_os = "macos")]
        {
            self.application_menu.frame_presented();
            if let Some(window) = self.window.as_ref() {
                super::reveal_staged_primary(
                    &mut self.primary_staged,
                    self.primary_shown
                        .load(std::sync::atomic::Ordering::Relaxed),
                    window.as_ref(),
                );
            }
        }
        self.device_loss.presented();
        self.robot.note_presented();
        let interval = self.vsync_interval;
        if let Some(present) = self.surface.as_mut() {
            present.note_frame(work, interval);
        }
    }

    // Takes what the present thread made of the frames it returned: a
    // presented frame reached the window, and a refused one leaves the
    // surface owing a frame, drawn again from the scene the renderer keeps.
    pub(super) fn settle_primary_frames(&mut self) {
        if let (Some(app), Some(present)) = (&mut self.app, &mut self.surface) {
            present.drain(app.renderer());
        }
        while let Some(frame) = self
            .surface
            .as_mut()
            .and_then(PrimaryPresent::take_returned)
        {
            match frame.outcome() {
                Some(PresentOutcome::Presented) => {
                    if let Some((after_render, work)) = frame.report_presented() {
                        self.primary_frame_shown(frame.started_at, after_render, work);
                    }
                }
                Some(PresentOutcome::Unchanged) | None => {}
                Some(PresentOutcome::Cancelled(_) | PresentOutcome::NotRun) => {
                    self.primary_surface_dirty = true;
                    let device = self.gpu_context.as_ref().map(|c| c.gpu.device.as_ref());
                    self.device_loss.note_if_device_invalid(device);
                    if let Some(window) = self.window.as_ref() {
                        request_redraw_once(window, &mut self.primary_redraw_pending);
                    }
                }
            }
        }
    }

    pub(super) fn handle_primary_frame_requested(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.settle_primary_frames();
        self.step_primary_present();
        if !self.primary_frames_enabled() {
            return;
        }
        let registry = Rc::clone(&self.native_window_registry);
        let frame_interval = self.frame_interval();
        let waiting_for_frame_cap = self
            .last_frame_start_time
            .and_then(|started_at| frame_interval.map(|interval| started_at + interval))
            .is_some_and(|deadline| deadline > Instant::now());
        let primary_visible = self.primary_visible();
        let direct_declaration_update = {
            let Some(app) = &mut self.app else {
                return;
            };
            let needs_redraw = app.frame_schedule().needs_frame;
            if !needs_redraw {
                return;
            }
            let direct_declaration_update = primary_declaration_host_needs_direct_update(
                primary_visible,
                self.settings.headless,
                needs_redraw,
                waiting_for_frame_cap,
            );
            if direct_declaration_update {
                trace_native_window!(
                    "primary declaration host proxy update visible={} headless={}",
                    primary_visible,
                    self.settings.headless
                );
                let update_result = update_declaration_host_frame(
                    app,
                    &registry,
                    &mut self.last_frame_start_time,
                    frame_interval,
                );
                self.robot.record_idle_update_result(update_result);
            }
            direct_declaration_update
        };

        if direct_declaration_update {
            self.sync_native_windows(event_loop);
        } else if waiting_for_frame_cap {
        } else if let Some(window) = &self.window {
            request_redraw_once(window, &mut self.primary_redraw_pending);
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum PrimaryUpdateMode {
    Initial,
    Regular,
}

pub(super) fn update_app_with_native_window_registry(
    app: &mut AppShell<WgpuRenderer>,
    registry: &Rc<crate::native_window::NativeWindowRegistry>,
) -> cranpose_app_shell::FrameUpdateResult {
    crate::native_window::with_native_window_registry(registry, || app.update())
}

pub(super) fn update_primary_app(
    app: &mut AppShell<WgpuRenderer>,
    registry: &Rc<crate::native_window::NativeWindowRegistry>,
    mode: PrimaryUpdateMode,
) -> cranpose_app_shell::FrameUpdateResult {
    crate::native_window::with_native_window_registry(registry, || match mode {
        PrimaryUpdateMode::Initial => app.settle_initial_frame(),
        PrimaryUpdateMode::Regular => app.update(),
    })
}

pub(super) fn update_declaration_host_frame(
    app: &mut AppShell<WgpuRenderer>,
    registry: &Rc<crate::native_window::NativeWindowRegistry>,
    last_frame_start_time: &mut Option<Instant>,
    frame_interval: Option<Duration>,
) -> cranpose_app_shell::FrameUpdateResult {
    let frame_started_at = Instant::now();
    let update_result = update_app_with_native_window_registry(app, registry);
    let presented = app.take_frame_owed();
    if presented {
        app.record_presented_frame(frame_started_at, Instant::now());
    }
    *last_frame_start_time = declaration_host_frame_anchor(
        *last_frame_start_time,
        frame_started_at,
        frame_interval,
        presented,
        app.frame_schedule().needs_frame,
    );
    update_result
}
