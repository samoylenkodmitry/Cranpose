//! Recovery of the desktop shell's GPU device. When the device is lost, the
//! next pass before the event loop waits opens another on the adapter (or on
//! a new adapter), configures every window's surface with it, hands it to
//! every window's renderer and gives the composition the new
//! [`GpuContext`](crate::GpuContext). The composition, its state and the
//! input it holds stay as they were.

use std::sync::Arc;

use cranpose_render_wgpu::DeviceLostHandler;
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};

use super::{App, primary_present::PrimaryPresent, request_primary_device};
use crate::{
    app_launcher::LaunchError,
    gpu_loss::{DrainedPresent, LossSignal, RecoveryStep},
};

/// What the shell knows about the losses of its devices. After
/// [`crate::gpu_loss::MAX_RECOVERIES`] recoveries without a frame, a lost
/// device ends the app with [`LaunchError::GpuDeviceLost`].
#[derive(Default)]
pub(super) struct DeviceLoss {
    signal: LossSignal,
    pending_present: DrainedPresent,
    proxy: Option<EventLoopProxy>,
    /// The GPU context the composition reads.
    content: Option<crate::gpu_context::GpuContextSlot>,
    /// The losses in a row a robot asked for, which the next pass before
    /// the event loop waits makes.
    #[cfg(feature = "robot")]
    robot_losses: u32,
}

impl DeviceLoss {
    pub(super) fn new(proxy: EventLoopProxy) -> Self {
        Self {
            proxy: Some(proxy),
            ..Self::default()
        }
    }

    /// What a renderer of the current device runs when that device is lost.
    pub(super) fn handler(&self, proxy: &EventLoopProxy) -> DeviceLostHandler {
        let proxy = proxy.clone();
        self.signal.handler(move || proxy.wake_up())
    }

    /// The GPU context for the composition: `gpu` until a recovery gives it
    /// the new device's.
    pub(super) fn share(&mut self, gpu: crate::GpuContext) -> crate::gpu_context::GpuContextSlot {
        let shared = crate::gpu_context::GpuContextSlot::replaceable(Some(gpu));
        self.content = Some(shared.clone());
        shared
    }

    pub(super) fn note_if_device_invalid(&self, device: Option<&wgpu::Device>) -> bool {
        if !self.signal.note_if_device_invalid(device) {
            return false;
        }
        self.wake();
        true
    }

    fn wake(&self) {
        if let Some(proxy) = &self.proxy {
            proxy.wake_up();
        }
    }

    /// A frame reached the screen, so the device works.
    pub(super) fn presented(&mut self) {
        self.pending_present = DrainedPresent::Presented;
    }

    pub(super) fn native_target<'a>(
        &'a mut self,
        registry: &'a std::rc::Rc<crate::native_window::NativeWindowRegistry>,
    ) -> super::native_frame::NativeDrawTarget<'a> {
        super::native_frame::NativeDrawTarget::new(registry, self)
    }

    pub(super) fn note_native_redraw(&mut self, outcome: super::native_frame::NativeRedraw) {
        match outcome {
            super::native_frame::NativeRedraw::Presented => {
                self.pending_present = DrainedPresent::Presented;
            }
            super::native_frame::NativeRedraw::DeviceInvalid => {
                self.signal.report_loss();
                self.wake();
            }
            super::native_frame::NativeRedraw::Settled => {}
        }
    }

    /// Asks the next pass before the event loop waits to lose the device
    /// `times` times in a row.
    #[cfg(feature = "robot")]
    pub(super) fn lose_for_robot(&mut self, times: u32) {
        self.robot_losses = times;
    }
}

impl App {
    /// Destroys the device the times a robot asked for, as driver resets
    /// would lose it, and recovers after each loss before any frame; then
    /// answers the robot.
    #[cfg(feature = "robot")]
    pub(super) fn serve_robot_device_losses(&mut self, event_loop: &dyn ActiveEventLoop) {
        let times = std::mem::take(&mut self.device_loss.robot_losses);
        if times == 0 {
            return;
        }
        for _ in 0..times {
            if let Some(context) = &self.gpu_context {
                crate::gpu_loss::lose_device(&context.gpu.device);
                self.device_loss
                    .note_if_device_invalid(Some(&context.gpu.device));
            }
            self.recover_lost_device(event_loop);
            if self.exiting {
                break;
            }
        }
        if let Some(controller) = &self.robot.controller {
            controller.respond(crate::robot::RobotResponse::Ok);
        }
    }

    /// Replaces a lost device, or ends the app when that keeps failing.
    pub(super) fn recover_lost_device(&mut self, event_loop: &dyn ActiveEventLoop) {
        if self.exiting {
            return;
        }
        let drained =
            std::mem::replace(&mut self.device_loss.pending_present, DrainedPresent::None);
        match self.device_loss.signal.begin_recovery(drained) {
            RecoveryStep::Healthy => return,
            RecoveryStep::Exhausted => {
                self.abort_launch(event_loop, LaunchError::GpuDeviceLost);
                return;
            }
            RecoveryStep::Recover => {}
        }
        if let Err(error) = self.replace_device() {
            log::error!("[gpu-device] no new device after a loss: {error}");
            self.device_loss.signal.report_loss();
            self.event_proxy.wake_up();
        }
    }

    fn replace_device(&mut self) -> Result<(), LaunchError> {
        let (Some(context), Some(app)) = (self.gpu_context.as_mut(), self.app.as_mut()) else {
            return Ok(());
        };
        let requirements = self.settings.gpu_requirements;
        let (adapter, (device, queue)) =
            match request_primary_device(&context.gpu.adapter, requirements) {
                Ok(opened) => (context.gpu.adapter.clone(), opened),
                Err(_) => {
                    let adapter = crate::wgpu_surface::request_adapter(
                        &context.gpu.instance,
                        self.surface.as_ref().and_then(PrimaryPresent::inline),
                    )
                    .map_err(LaunchError::NoAdapter)?;
                    let opened = request_primary_device(&adapter, requirements)
                        .map_err(LaunchError::DeviceCreate)?;
                    (adapter, opened)
                }
            };
        log::warn!("[gpu-device] opened a new device after the last one was lost");
        let backend = adapter.get_info().backend;
        let downlevel = adapter.get_downlevel_capabilities().flags;
        context.gpu.adapter = adapter;
        context.gpu.device = Arc::new(device);
        context.gpu.queue = Arc::new(queue);
        context.adapter_backend = backend;
        let handler = self.device_loss.handler(&self.event_proxy);
        let gpu = &context.gpu;
        let target = |format| cranpose_render_wgpu::GpuTarget {
            device: Arc::clone(&gpu.device),
            queue: Arc::clone(&gpu.queue),
            surface_format: crate::surface_format::display_surface_view_format(format),
            adapter_backend: backend,
            adapter_downlevel: downlevel,
        };
        let hand_over = |renderer: &mut cranpose_render_wgpu::WgpuRenderer, format| {
            renderer.set_device_lost_handler(Arc::clone(&handler));
            renderer.init_gpu(target(format));
        };
        if let (Some(present), Some(config)) = (self.surface.as_mut(), &self.surface_config) {
            let renderer = app.renderer();
            renderer.set_device_lost_handler(Arc::clone(&handler));
            match present.recover(renderer, target(config.format)) {
                Some(surface) => {
                    surface.configure(&gpu.device, config);
                    hand_over(renderer, config.format);
                }
                // The next steps of the window's frames take the surface
                // back from the present thread.
                None => self.event_proxy.wake_up(),
            }
        }
        for native in self.native_windows.values_mut() {
            native
                .surface
                .configure(&gpu.device, &native.surface_config);
            if let Some(mut surface) = super::native_surface(app, native) {
                hand_over(surface.renderer(), native.surface_config.format);
            }
            native.surface_dirty = true;
            native.window.request_redraw();
        }
        if let Some(content) = &self.device_loss.content {
            content.set(gpu.clone());
        }
        app.request_root_render();
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        Ok(())
    }
}
