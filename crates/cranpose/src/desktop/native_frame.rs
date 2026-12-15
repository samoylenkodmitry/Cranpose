use std::{rc::Rc, time::Instant};

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;

use super::{
    App, DesktopGpuContext, NativeWindowSurface, log_desktop_frame_telemetry, native_surface,
    native_window_timing_enabled, native_window_trace_enabled, note_native_window_presented,
    occlusion_leaves_a_frame_owed, pace_after_empty_redraw, presented_frame_anchor,
    print_native_window_timing, print_native_window_trace, should_chain_no_vsync_redraw,
    surface_reconfigure_requires_redraw, update_app_with_native_window_registry,
};
use crate::{
    desktop::apple_pool,
    native_window::{self, NativeWindowOptions},
    wgpu_surface::{
        PresentStep, SurfaceFrame, SurfaceRenderAction, current_surface_texture,
        present_initial_placeholder_frame_cleared_to, render_surface_frame, surface_present_step,
        surface_render_action,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NativeRedraw {
    Presented,
    Settled,
    DeviceInvalid,
}

pub(super) struct NativeDrawTarget<'a> {
    registry: &'a Rc<native_window::NativeWindowRegistry>,
    device_loss: &'a mut super::device_loss::DeviceLoss,
}

impl<'a> NativeDrawTarget<'a> {
    pub(super) fn new(
        registry: &'a Rc<native_window::NativeWindowRegistry>,
        device_loss: &'a mut super::device_loss::DeviceLoss,
    ) -> Self {
        Self {
            registry,
            device_loss,
        }
    }
}

fn render_native_output(
    renderer: &mut WgpuRenderer,
    output: &wgpu::SurfaceTexture,
    native: &mut NativeWindowSurface,
) -> NativeRedraw {
    let config = &native.surface_config;
    let result = render_surface_frame(
        renderer,
        output,
        config.format,
        (config.width, config.height),
    );
    match surface_render_action(result, renderer.try_device(), "native window") {
        SurfaceRenderAction::Present => NativeRedraw::Presented,
        SurfaceRenderAction::Unchanged => {
            native.surface_dirty = false;
            native.robot.note_presented();
            NativeRedraw::Settled
        }
        SurfaceRenderAction::Retry => {
            native.window.request_redraw();
            NativeRedraw::Settled
        }
        SurfaceRenderAction::WaitForRecovery => {
            if crate::gpu_loss::poll_if_device_invalid(renderer.try_device()) {
                NativeRedraw::DeviceInvalid
            } else {
                NativeRedraw::Settled
            }
        }
    }
}

pub(super) fn present_native_frame_owed_while_hidden(
    native: &mut NativeWindowSurface,
    event: &winit::event::WindowEvent,
) {
    if let winit::event::WindowEvent::Occluded(occluded) = event
        && occlusion_leaves_a_frame_owed(*occluded)
    {
        native.surface.forget_presented_images();
        native.surface_dirty = true;
        native.window.request_redraw();
    }
}

// Configures a native window's `surface` with `config` and shows the
// window's background on it until its first frame.
pub(super) fn show_native_surface_cleared(
    context: &DesktopGpuContext,
    surface: &wgpu::Surface<'static>,
    config: &wgpu::SurfaceConfiguration,
    options: &NativeWindowOptions,
) {
    surface.configure(&context.gpu.device, config);
    let placeholder_presented = present_initial_placeholder_frame_cleared_to(
        surface,
        &context.gpu.device,
        &context.gpu.queue,
        config.format,
        "native window initial present",
        cranpose_render_wgpu::frame_clear_color(options.transparent),
    );
    trace_native_window_timing!(
        "{} placeholder_presented={placeholder_presented}",
        options.title
    );
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "native window frames in their module"
)]
impl App {
    // Updates `app`, then takes the next image of the surface `native`
    // holds, draws the frame it owes into it and presents it.
    fn redraw_native_window(
        app: &mut AppShell<WgpuRenderer>,
        native: &mut NativeWindowSurface,
        registry: &Rc<native_window::NativeWindowRegistry>,
    ) -> NativeRedraw {
        apple_pool::drain_after(|| Self::redraw_native_window_inner(app, native, registry))
    }

    pub(super) fn draw_native(
        app: &mut AppShell<WgpuRenderer>,
        native: &mut NativeWindowSurface,
        target: &mut NativeDrawTarget<'_>,
    ) -> bool {
        let outcome = Self::redraw_native_window(app, native, target.registry);
        target.device_loss.note_native_redraw(outcome);
        outcome == NativeRedraw::Presented
    }

    pub(super) fn present_before_the_desktop_composites(
        app: &mut AppShell<WgpuRenderer>,
        native: &mut NativeWindowSurface,
        target: &mut NativeDrawTarget<'_>,
        why: &str,
    ) {
        let started = Instant::now();
        let presented = Self::draw_native(app, native, target);
        trace_native_window_timing!(
            "{} {} presented={presented} in {}ms",
            native.options.title,
            why,
            started.elapsed().as_millis()
        );
    }

    pub(super) fn present_first_native_frame(
        &mut self,
        app: &mut AppShell<WgpuRenderer>,
        native: &mut NativeWindowSurface,
    ) {
        let mut target = NativeDrawTarget::new(&self.native_window_registry, &mut self.device_loss);
        Self::present_before_the_desktop_composites(app, native, &mut target, "first frame");
    }

    fn redraw_native_window_inner(
        app: &mut AppShell<WgpuRenderer>,
        native: &mut NativeWindowSurface,
        registry: &Rc<native_window::NativeWindowRegistry>,
    ) -> NativeRedraw {
        if !native.presentable() {
            return NativeRedraw::Settled;
        }
        let frame_started_at = Instant::now();
        update_app_with_native_window_registry(app, registry);
        if !registry.declares(native.key) {
            return NativeRedraw::Settled;
        }
        let after_update = Instant::now();
        let Some(mut surface) = native_surface(app, native) else {
            return NativeRedraw::Settled;
        };
        let frame_owed = surface.take_frame_owed();
        let present = surface_present_step(native.surface_dirty, frame_owed, &mut surface);
        pace_after_empty_redraw(
            &mut native.last_frame_start_time,
            &mut native.last_redraw_empty,
            frame_started_at,
            present == PresentStep::Present,
        );
        if present != PresentStep::Present {
            native.robot.note_skipped_present(present);
            return NativeRedraw::Settled;
        }
        native.surface_dirty = true;

        let acquire_started_at = Instant::now();
        let output = match Self::acquire_native_frame(app, native, frame_started_at) {
            Ok(output) => output,
            Err(outcome) => return outcome,
        };
        let after_acquire = Instant::now();

        let Some(mut surface) = native_surface(app, native) else {
            return NativeRedraw::Settled;
        };
        let outcome = render_native_output(surface.renderer(), &output, native);
        if outcome != NativeRedraw::Presented {
            return outcome;
        }
        let after_render = Instant::now();

        native.window.pre_present_notify();
        surface.renderer().present(output);
        note_native_window_presented(native.state, true);
        native.robot.note_presented();
        let after_present = Instant::now();
        trace_native_window_timing!(
            "{} presented {}x{} key={:?}",
            native.options.title,
            native.surface_config.width,
            native.surface_config.height,
            native.key
        );
        native.surface_dirty = false;
        app.record_presented_frame(frame_started_at, after_render);
        log_desktop_frame_telemetry(
            (frame_started_at, None),
            after_update,
            after_acquire,
            after_render,
            after_present,
            "native",
        );
        native.last_frame_start_time = Some(presented_frame_anchor(
            frame_started_at,
            native.frame_interval(app.frame_pacing_mode()),
            after_acquire.duration_since(acquire_started_at),
        ));
        let needs_frame =
            native_surface(app, native).is_some_and(|surface| surface.frame_schedule().needs_frame);
        if should_chain_no_vsync_redraw(native.frame_interval(app.frame_pacing_mode()), needs_frame)
        {
            native.window.request_redraw();
        }
        NativeRedraw::Presented
    }

    fn acquire_native_frame(
        app: &mut AppShell<WgpuRenderer>,
        native: &mut NativeWindowSurface,
        frame_started_at: Instant,
    ) -> Result<wgpu::SurfaceTexture, NativeRedraw> {
        let device_invalid = |app: &mut AppShell<WgpuRenderer>| {
            native_surface(app, native).is_some_and(|mut s| {
                crate::gpu_loss::poll_if_device_invalid(s.renderer().try_device())
            })
        };
        match current_surface_texture(&native.surface, "native window") {
            SurfaceFrame::Ready(output) => Ok(output),
            SurfaceFrame::Reconfigure => {
                if device_invalid(app) {
                    return Err(NativeRedraw::DeviceInvalid);
                }
                trace_native_window!("redraw surface outdated key={:?}", native.key);
                let size = native.window.surface_size();
                Self::resize_native_surface(app, native, size.width, size.height);
                if surface_reconfigure_requires_redraw(size.width, size.height) {
                    native.window.request_redraw();
                }
                Err(NativeRedraw::Settled)
            }
            SurfaceFrame::Skip => {
                if device_invalid(app) {
                    return Err(NativeRedraw::DeviceInvalid);
                }
                trace_native_window!("redraw surface unavailable key={:?}", native.key);
                pace_after_empty_redraw(
                    &mut native.last_frame_start_time,
                    &mut native.last_redraw_empty,
                    frame_started_at,
                    false,
                );
                Err(NativeRedraw::Settled)
            }
        }
    }
}

#[cfg(feature = "robot")]
pub(super) fn native_idle_wait_summary(
    app: &mut AppShell<WgpuRenderer>,
    native_windows: &cranpose_core::collections::map::HashMap<
        winit::window::WindowId,
        NativeWindowSurface,
    >,
) -> String {
    use cranpose_render_common::Renderer as _;

    let mut summary = String::new();
    #[expect(
        clippy::iter_over_hash_type,
        reason = "diagnostic summary of open native windows; iteration order does not affect idle check"
    )]
    for native in native_windows.values() {
        let Some(mut surface) = native_surface(app, native) else {
            continue;
        };
        let waiting = native.robot.target.is_some()
            || surface.needs_redraw()
            || surface.frame_owed()
            || native.surface_dirty;
        if !waiting {
            continue;
        }
        let (width, height) = surface.buffer_size();
        let shows_scene = surface.renderer().shows_scene(width, height);
        summary.push_str(&format!(
            "; native({:?} gen={} target={:?} redraw={} owed={} dirty={} awaits_pipelines={} warmup={} shows_scene={})",
            native.options.title,
            native.robot.generation,
            native.robot.target,
            surface.needs_redraw(),
            surface.frame_owed(),
            native.surface_dirty,
            surface.renderer().awaits_pipelines(),
            surface.renderer().needs_frame_warmup(),
            shows_scene,
        ));
    }
    summary
}
