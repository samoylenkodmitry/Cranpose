use std::{
    cell::RefCell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use cranpose_app_shell::{AppShell, default_root_key};
use cranpose_platform_desktop_winit::DesktopWinitPlatform;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_services::{LifecycleState, advance_lifecycle, current_lifecycle_state};
use cranpose_ui::EdgeInsets;
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalPosition,
    event::{ButtonSource, ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::{Window, WindowAttributes, WindowId},
};

use crate::{
    app_launcher::{AppSettings, LaunchError},
    gpu_start::{GpuStart, OpenedDevice, OpenedGpu},
    wgpu_surface::{
        PresentStep, SurfaceFrame, SurfaceRenderAction, current_surface_texture,
        present_initial_placeholder_frame, render_surface_frame, surface_present_step,
        surface_render_action,
    },
    winit_pointer::{
        is_primary_pointer_button, other_mouse_button, pointer_source_from_button,
        pointer_source_from_winit,
    },
    winit_touch::{button_finger, kind_finger, source_finger},
};

struct GpuResources {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    /// Where a lost device's successor opens.
    adapter: wgpu::Adapter,
    device: Arc<wgpu::Device>,
    config: wgpu::SurfaceConfiguration,
    surface_dirty: bool,
}

// What a redraw left the display.
enum Redraw {
    Presented,
    // The display already shows the scene as far as it can be drawn. The
    // renderer may still wait for a pipeline or for a fill it held back, and
    // nothing wakes the app when that is ready.
    Unchanged,
    // The surface gave no image or had to be configured again, so the frame
    // it owes is still to draw.
    Owed,
    // The display needs no frame, or the app is off screen.
    Settled,
}

struct IosApp<F: FnMut() + 'static> {
    #[cfg(feature = "webview")]
    webviews: crate::webview_host::WebViews<wry::WebView>,
    #[cfg(feature = "webview")]
    webview_wake: Rc<dyn Fn()>,
    settings: AppSettings,
    content: Option<Rc<RefCell<F>>>,
    window: Option<Arc<dyn Window>>,
    gpu_start: GpuStart,
    gpu: Option<GpuResources>,
    gpu_content: Option<crate::gpu_context::GpuContextSlot>,
    shell: Option<AppShell<WgpuRenderer>>,
    accessibility: Option<super::accessibility::IosAccessibilityBridge>,
    platform: DesktopWinitPlatform,
    platform_env: Rc<crate::platform_env::PlatformEnvironment>,
    last_keyboard_bottom: f32,
    event_proxy: EventLoopProxy,
    launch_error: Rc<RefCell<Option<LaunchError>>>,
    touch_router: cranpose_app_shell::TouchRouter<winit::event::FingerId>,
    touch_clock: Option<objc2::rc::Retained<super::touch_clock::TouchClock>>,
    display_link: Option<super::display_link::FramePacer>,
    touch_moved: bool,
    initial_present_pending: bool,
    next_off_screen_render: Option<Instant>,
    device_loss: crate::gpu_loss::LossSignal,
    device_loss_drill: crate::gpu_loss::LossDrill,
    memory_pressure: crate::platform_env::PressureSignal,
}

const OFF_SCREEN_RENDER_PERIOD: Duration = Duration::from_millis(16);

// A sample at `(x, y)` with the time UIKit gave a finger's touch; a pen or a
// mouse has no finger here.
fn touch_sample(
    clock: Option<&super::touch_clock::TouchClock>,
    finger: Option<winit::event::FingerId>,
    position: cranpose_ui::Point,
) -> cranpose_app_shell::TouchSample {
    cranpose_app_shell::TouchSample::new(position.x, position.y).with_time_ms(
        clock
            .zip(finger)
            .and_then(|(clock, finger)| clock.time_ms(finger)),
    )
}

impl<F: FnMut() + 'static> IosApp<F> {
    // The left-edge back swipe, drop target, and the clock that times every touch.
    fn install_gesture_recognizers(&mut self, window: &dyn Window) {
        super::back_gesture::register(window);
        super::drag_and_drop::register(window, self.event_proxy.clone());
        self.touch_clock = super::touch_clock::install(window);
    }

    /// Presses or releases a pointer button: the primary one of a finger, a
    /// pen or a mouse through the touch router, and a mouse's other buttons
    /// as the shell's other mouse buttons. Returns whether a node took it.
    fn pointer_button(
        &mut self,
        state: ElementState,
        position: PhysicalPosition<f64>,
        button: &ButtonSource,
    ) -> bool {
        let logical = self.platform.pointer_position(position);
        let Some(shell) = self.shell.as_mut() else {
            return false;
        };
        shell.set_pointer_source(pointer_source_from_button(button));
        if !is_primary_pointer_button(button) {
            let Some(button) = other_mouse_button(button) else {
                return false;
            };
            shell.set_cursor(logical.x, logical.y);
            let mut surface = shell.primary();
            return match state {
                ElementState::Pressed => surface.mouse_button_pressed(button),
                ElementState::Released => surface.mouse_button_released(button),
            };
        }
        let finger = button_finger(button);
        let sample = touch_sample(self.touch_clock.as_deref(), finger, logical);
        match state {
            ElementState::Pressed => self.touch_router.press(shell, finger, sample),
            ElementState::Released => self.touch_router.release(shell, finger, sample),
        }
    }

    fn new(
        settings: AppSettings,
        content: F,
        event_proxy: EventLoopProxy,
        launch_error: Rc<RefCell<Option<LaunchError>>>,
        gpu_start: GpuStart,
    ) -> Self {
        let device_loss = crate::gpu_loss::LossSignal::default();
        let drill_proxy = event_proxy.clone();
        let device_loss_drill = crate::gpu_loss::LossDrill::from_launch_args(|| {
            device_loss.handler(move || drill_proxy.wake_up())
        });
        let pressure_proxy = event_proxy.clone();
        let memory_pressure = crate::platform_env::PressureSignal::new(move || {
            pressure_proxy.wake_up();
        });
        Self {
            #[cfg(feature = "webview")]
            webviews: Default::default(),
            #[cfg(feature = "webview")]
            webview_wake: crate::wry_webview::wake_callback(&event_proxy),
            settings,
            content: Some(Rc::new(RefCell::new(content))),
            window: None,
            gpu_start,
            gpu: None,
            gpu_content: None,
            shell: None,
            accessibility: None,
            platform: DesktopWinitPlatform::default(),
            platform_env: crate::platform_env::PlatformEnvironment::new(),
            last_keyboard_bottom: 0.0,
            event_proxy,
            launch_error,
            touch_router: cranpose_app_shell::TouchRouter::default(),
            touch_clock: None,
            display_link: None,
            touch_moved: false,
            initial_present_pending: false,
            next_off_screen_render: None,
            device_loss,
            device_loss_drill,
            memory_pressure,
        }
    }

    fn drain_memory_pressure(&mut self) {
        if let Some(shell) = self.shell.as_mut()
            && self.memory_pressure.take()
        {
            crate::platform_env::apply_memory_pressure(shell);
        }
    }

    fn pump_off_screen(&mut self, event_loop: &dyn ActiveEventLoop) {
        if !cranpose_services::background_active() || !super::background::app_is_off_screen() {
            self.next_off_screen_render = None;
        } else {
            let pending_ui = self.shell.as_ref().is_some_and(AppShell::has_pending_ui);
            let due = self
                .next_off_screen_render
                .is_some_and(|at| at <= Instant::now());
            if pending_ui || due {
                self.render();
                self.next_off_screen_render =
                    pending_ui.then(|| Instant::now() + OFF_SCREEN_RENDER_PERIOD);
            }
        }
        self.schedule_wake(event_loop);
    }

    fn schedule_wake(&self, event_loop: &dyn ActiveEventLoop) {
        let accessibility = self
            .accessibility
            .as_ref()
            .and_then(super::accessibility::IosAccessibilityBridge::wake_deadline);
        // The shell's timed events, its trim at rest among them.
        let timed = self
            .shell
            .as_ref()
            .and_then(|shell| shell.frame_schedule().next_deadline);
        let wake = self
            .next_off_screen_render
            .into_iter()
            .chain(accessibility)
            .chain(timed)
            .min();
        event_loop.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn publish_held_accessibility(&mut self) {
        let (Some(accessibility), Some(shell)) = (self.accessibility.as_mut(), self.shell.as_mut())
        else {
            return;
        };
        if accessibility
            .wake_deadline()
            .is_some_and(|deadline| deadline <= Instant::now())
        {
            accessibility.sync(
                shell,
                #[cfg(feature = "webview")]
                &self.webviews,
            );
        }
    }

    /// Opens a new device when the one in use was lost and hands it to the
    /// renderer, keeping the composition, its state and its input; ends the
    /// app when devices keep getting lost.
    fn recover_lost_device(&mut self, event_loop: &dyn ActiveEventLoop) {
        use crate::gpu_loss::{DrainedPresent, RecoveryStep};
        match self.device_loss.begin_recovery(DrainedPresent::None) {
            RecoveryStep::Healthy => return,
            RecoveryStep::Exhausted => {
                self.abort(event_loop, LaunchError::GpuDeviceLost);
                return;
            }
            RecoveryStep::Recover => {}
        }
        let Some(adapter) = self.gpu.as_ref().map(|gpu| &gpu.adapter) else {
            return;
        };
        // The next device gets the memory that the last one held.
        if let Some(shell) = self.shell.as_mut() {
            shell.renderer().release_gpu();
        }
        let (device, queue) = match request_ios_device(adapter) {
            Ok(pair) => pair,
            Err(error) => {
                log::error!("[gpu-device] no new device after a loss: {error}");
                self.device_loss.report_loss();
                // `about_to_wait` runs inside `ProcessingRedraws` on `winit-uikit`,
                // where `window.request_redraw()` trips an internal state assertion.
                self.event_proxy.wake_up();
                return;
            }
        };
        let (Some(gpu), Some(shell)) = (self.gpu.as_mut(), self.shell.as_mut()) else {
            return;
        };
        let device = Arc::new(device);
        let queue = Arc::new(queue);
        gpu.surface.configure(&device, &gpu.config);
        let loss_proxy = self.event_proxy.clone();
        let renderer = shell.renderer();
        renderer.set_device_lost_handler(self.device_loss.handler(move || loss_proxy.wake_up()));
        renderer.init_gpu(cranpose_render_wgpu::GpuTarget::on_adapter(
            &gpu.adapter,
            Arc::clone(&device),
            Arc::clone(&queue),
            crate::surface_format::display_surface_view_format(gpu.config.format),
        ));
        gpu.device = Arc::clone(&device);
        gpu.surface_dirty = true;
        if let Some(content) = &self.gpu_content {
            content.set(crate::GpuContext {
                instance: gpu.instance.clone(),
                adapter: gpu.adapter.clone(),
                device,
                queue,
            });
        }
        shell.request_root_render();
        // `about_to_wait` runs inside `ProcessingRedraws` on `winit-uikit`,
        // where `window.request_redraw()` trips an internal state assertion.
        self.event_proxy.wake_up();
        log::warn!("[gpu-device] opened a new device after the last one was lost");
    }

    fn abort(&self, event_loop: &dyn ActiveEventLoop, error: LaunchError) {
        log::error!("iOS launch error: {error}");
        *self.launch_error.borrow_mut() = Some(error);
        event_loop.exit();
        // `winit-uikit` ignores `ActiveEventLoop::exit`, so end the process
        // directly when the loop does not start exiting.
        if !event_loop.exiting() {
            std::process::exit(1);
        }
    }

    fn refresh_environment(&mut self, window: &Arc<dyn Window>) {
        let insets = safe_area_insets(window);
        self.platform_env.set_safe_area(insets);
        if let Some(shell) = self.shell.as_mut() {
            shell.set_safe_area(insets);
        }
        let theme_changed = window.theme().is_some_and(|theme| {
            self.platform_env.set_system_theme(match theme {
                winit::window::Theme::Dark => cranpose_services::SystemTheme::Dark,
                winit::window::Theme::Light => cranpose_services::SystemTheme::Light,
            })
        });
        if theme_changed && let Some(shell) = self.shell.as_mut() {
            shell.request_root_render();
        }
    }

    fn reconfigure(&mut self, width: u32, height: u32, scale_factor: f64) {
        let width = width.max(1);
        let height = height.max(1);
        if let (Some(gpu), Some(shell)) = (self.gpu.as_mut(), self.shell.as_mut()) {
            gpu.config.width = width;
            gpu.config.height = height;
            gpu.surface.configure(&gpu.device, &gpu.config);
            gpu.surface_dirty = true;

            let density = (scale_factor as f32).max(f32::EPSILON);
            self.platform.set_scale_factor(scale_factor);
            shell.set_density(density);
            shell.set_buffer_size(width, height);
            shell.set_viewport(width as f32 / density, height as f32 / density);
            cranpose_services::publish_host_surface_size(
                cranpose_services::host_surface::HostSurfaceSize {
                    width: width as f32 / density,
                    height: height as f32 / density,
                    scale: density,
                },
            );
            shell.mark_dirty();
        }
    }

    fn follow_keyboard(&mut self) {
        if !super::keyboard::keyboard_poll_active() {
            return;
        }
        if let Some(bottom) = super::keyboard::poll_keyboard_bottom_inset()
            && (self.last_keyboard_bottom - bottom).abs() > 0.5
        {
            self.last_keyboard_bottom = bottom;
            self.platform_env.set_ime_insets(EdgeInsets {
                bottom,
                ..EdgeInsets::default()
            });
            if let Some(shell) = self.shell.as_mut() {
                shell.mark_dirty();
            }
        }
        self.event_proxy.wake_up();
    }

    fn render(&mut self) -> Redraw {
        #[cfg(feature = "webview")]
        self.webviews.dispatch(&self.platform_env.native_views);
        self.follow_keyboard();

        if let (Some(accessibility), Some(shell)) =
            (self.accessibility.as_mut(), self.shell.as_mut())
        {
            accessibility.drain_activations(shell);
            accessibility.drain_value_steps(shell);
            accessibility.drain_scrolls(shell);
            accessibility.drain_dismissals(shell);
            accessibility.drain_jumps(shell);
            accessibility.drain_escapes(shell);
            accessibility.drain_custom_actions(shell);
            accessibility.drain_magic_taps(shell);
            accessibility.drain_focus(shell);
        }

        let (Some(gpu), Some(shell)) = (self.gpu.as_mut(), self.shell.as_mut()) else {
            return Redraw::Settled;
        };
        sync_ime_with_shell(shell);

        let dirty_before = gpu.surface_dirty;
        let update_result = if self.initial_present_pending {
            shell.settle_initial_frame()
        } else {
            shell.update()
        };
        #[cfg(feature = "webview")]
        crate::wry_webview::sync(
            &mut self.webviews,
            &self.platform_env.native_views,
            Some(shell),
            self.window.as_ref(),
            &self.webview_wake,
        );
        if self.accessibility.is_none() {
            self.accessibility =
                super::accessibility::IosAccessibilityBridge::new(self.event_proxy.clone());
        }
        if let Some(accessibility) = self.accessibility.as_mut() {
            accessibility.sync(
                shell,
                #[cfg(feature = "webview")]
                &self.webviews,
            );
        }
        if hold_off_screen_surface(gpu) {
            return Redraw::Settled;
        }
        let PresentStep::Present = surface_present_step(
            dirty_before,
            update_result.visual_changed,
            &mut shell.primary(),
        ) else {
            return Redraw::Unchanged;
        };

        self.present_surface()
    }

    fn present_surface(&mut self) -> Redraw {
        let (Some(gpu), Some(shell)) = (self.gpu.as_mut(), self.shell.as_mut()) else {
            return Redraw::Settled;
        };
        match current_surface_texture(&gpu.surface, "ios") {
            SurfaceFrame::Ready(frame) => {
                let size = shell.buffer_size();
                let result =
                    render_surface_frame(shell.renderer(), &frame, gpu.config.format, size);
                match surface_render_action(result, Some(&gpu.device), "ios") {
                    SurfaceRenderAction::Present => {
                        shell.renderer().present(frame);
                        gpu.surface_dirty = false;
                        self.initial_present_pending = false;
                        self.device_loss.presented();
                        self.device_loss_drill.presented();
                        Redraw::Presented
                    }
                    SurfaceRenderAction::Unchanged => {
                        gpu.surface_dirty = false;
                        self.initial_present_pending = false;
                        Redraw::Unchanged
                    }
                    SurfaceRenderAction::Retry => {
                        gpu.surface_dirty = true;
                        Redraw::Owed
                    }
                    SurfaceRenderAction::WaitForRecovery => {
                        self.device_loss.note_if_device_invalid(Some(&gpu.device));
                        gpu.surface_dirty = true;
                        Redraw::Settled
                    }
                }
            }
            SurfaceFrame::Reconfigure => {
                gpu.surface_dirty = true;
                if self.device_loss.note_if_device_invalid(Some(&gpu.device)) {
                    return Redraw::Settled;
                }
                gpu.surface.configure(&gpu.device, &gpu.config);
                shell.mark_dirty();
                Redraw::Owed
            }
            SurfaceFrame::Skip => {
                gpu.surface_dirty = true;
                if self.device_loss.note_if_device_invalid(Some(&gpu.device)) {
                    return Redraw::Settled;
                }
                log::warn!("iOS surface gave no image in a second; drawing the frame again");
                Redraw::Owed
            }
        }
    }

    fn redraw(&mut self) {
        objc2::rc::autoreleasepool(|_| match self.render() {
            Redraw::Presented => self.request_owed_frame(),
            Redraw::Unchanged => {
                self.touch_moved = false;
                self.request_owed_frame();
            }
            // Nothing else asks iOS to draw this frame again.
            Redraw::Owed => self.event_proxy.wake_up(),
            Redraw::Settled => {
                self.touch_moved = false;
                self.set_frame_pacing(super::display_link::FrameRateMode::Idle);
            }
        });
    }

    fn handle_occlusion(&mut self, window: &Arc<dyn Window>, occluded: bool) {
        follow_occlusion(occluded);
        if occluded {
            self.touch_moved = false;
            self.set_frame_pacing(super::display_link::FrameRateMode::Idle);
        } else {
            if let Some(gpu) = self.gpu.as_mut() {
                gpu.surface.forget_presented_images();
                gpu.surface_dirty = true;
            }
            window.request_redraw();
        }
    }

    fn init_shell(
        &mut self,
        window: &Arc<dyn Window>,
        renderer: WgpuRenderer,
        content: Rc<RefCell<F>>,
        shared_gpu: &crate::gpu_context::GpuContextSlot,
        size: (u32, u32),
        density: f32,
    ) -> (
        AppShell<WgpuRenderer>,
        Option<super::accessibility::IosAccessibilityBridge>,
    ) {
        let env_for_shell = Rc::clone(&self.platform_env);
        let (width, height) = size;
        let mut shell = AppShell::new_with_display_scale(
            renderer,
            default_root_key(),
            crate::gpu_context::provide_gpu_context_slot(shared_gpu.clone(), move || {
                env_for_shell.compose_root(|| content.borrow_mut()());
            }),
            (width, height),
            (width as f32 / density, height as f32 / density),
            super::accessibility::initial_display_scale(density),
        );
        shell.app_context().enter(super::clipboard::register);
        shell.app_context().enter(super::keyboard::register);
        self.install_gesture_recognizers(&**window);
        shell.set_semantics_enabled(true);
        self.settings.developer_tools.install(&mut shell);
        shell.set_safe_area(self.platform_env.safe_area());
        let mut accessibility =
            super::accessibility::IosAccessibilityBridge::new(self.event_proxy.clone());
        if let Some(accessibility) = accessibility.as_mut() {
            accessibility.sync(
                &mut shell,
                #[cfg(feature = "webview")]
                &self.webviews,
            );
        }
        install_ios_wakers(&mut shell, &self.event_proxy);
        (shell, accessibility)
    }

    fn set_frame_pacing(&self, mode: super::display_link::FrameRateMode) -> bool {
        let (Some(link), Some(mtm)) = (&self.display_link, objc2::MainThreadMarker::new()) else {
            return false;
        };
        let view = self.window.as_deref().and_then(super::scene::winit_view);
        link.set_for_view(view.as_deref(), mtm, mode);
        true
    }

    fn request_owed_frame(&mut self) {
        let needs_frame = self
            .shell
            .as_ref()
            .is_some_and(|shell| shell.frame_schedule().needs_frame);
        let keep_active = needs_frame || std::mem::take(&mut self.touch_moved);
        let mode = if keep_active {
            super::display_link::FrameRateMode::DisplayMax
        } else {
            super::display_link::FrameRateMode::Idle
        };
        if !self.set_frame_pacing(mode) && needs_frame {
            self.event_proxy.wake_up();
        }
    }
}

impl<F: FnMut() + 'static> ApplicationHandler for IosApp<F> {
    fn resumed(&mut self, _event_loop: &dyn ActiveEventLoop) {
        advance_lifecycle(LifecycleState::Resumed);
    }

    fn suspended(&mut self, _event_loop: &dyn ActiveEventLoop) {
        self.touch_moved = false;
        self.set_frame_pacing(super::display_link::FrameRateMode::Idle);
        // UIKit makes the app inactive under a system sheet such as Face ID,
        // under Control Center and in the app switcher. The app stays on the
        // screen there; `Occluded` reports when it leaves.
        if current_lifecycle_state() == LifecycleState::Resumed {
            advance_lifecycle(LifecycleState::Paused);
        }
    }

    fn proxy_wake_up(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.drain_memory_pressure();
        if let Some(shell) = self.shell.as_mut() {
            crate::external_drag_queue::drain_into_shell(shell);
            shell.run_pending_tasks();
        }
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        self.pump_off_screen(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
        self.drain_memory_pressure();
        self.recover_lost_device(event_loop);
    }

    fn new_events(&mut self, event_loop: &dyn ActiveEventLoop, cause: winit::event::StartCause) {
        if matches!(cause, winit::event::StartCause::ResumeTimeReached { .. }) {
            self.publish_held_accessibility();
            // A timed event came due: the next redraw updates the shell or
            // draws what the renderer held back.
            if let (Some(shell), Some(window)) = (&self.shell, &self.window) {
                let schedule = shell.frame_schedule();
                if schedule.needs_update || schedule.needs_frame {
                    window.request_redraw();
                }
            }
            self.pump_off_screen(event_loop);
        }
    }

    fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window: Arc<dyn Window> = match event_loop.create_window(WindowAttributes::default()) {
            Ok(window) => window.into(),
            Err(error) => {
                self.abort(event_loop, LaunchError::WindowCreate(error));
                return;
            }
        };

        let (gpu, surface) = match self.gpu_start.for_window(&window, request_ios_device) {
            Ok(opened) => opened,
            Err(error) => {
                self.abort(event_loop, error);
                return;
            }
        };
        let OpenedGpu {
            instance,
            adapter,
            device,
            queue,
        } = gpu;

        let size = window.surface_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
        let config = match ios_surface_config(&surface, &adapter, width, height) {
            Ok(config) => config,
            Err(error) => {
                self.abort(event_loop, error);
                return;
            }
        };

        let device = Arc::new(device);
        let queue = Arc::new(queue);
        crate::wgpu_surface::configure_initial_surface(&surface, &device, &config);
        present_initial_placeholder_frame(
            &surface,
            &device,
            &queue,
            config.format,
            "ios initial present",
        );

        let scale_factor = window.scale_factor();
        let density = (scale_factor as f32).max(f32::EPSILON);
        self.platform.set_scale_factor(scale_factor);
        self.refresh_environment(&window);

        let fonts = self.settings.resolve_fonts();
        let mut renderer = crate::gpu_memory_budget::apply(WgpuRenderer::with_text_fonts(fonts));
        let loss_proxy = self.event_proxy.clone();
        renderer.set_device_lost_handler(self.device_loss.handler(move || loss_proxy.wake_up()));
        renderer.init_gpu(cranpose_render_wgpu::GpuTarget::on_adapter(
            &adapter,
            Arc::clone(&device),
            Arc::clone(&queue),
            crate::surface_format::display_surface_view_format(config.format),
        ));

        let Some(content) = self.content.take() else {
            self.abort(event_loop, LaunchError::ContentUnavailable);
            return;
        };
        let shared_gpu = crate::gpu_context::GpuContextSlot::replaceable(Some(crate::GpuContext {
            instance: instance.clone(),
            adapter: adapter.clone(),
            device: Arc::clone(&device),
            queue,
        }));
        let (shell, accessibility) = self.init_shell(
            &window,
            renderer,
            content,
            &shared_gpu,
            (width, height),
            density,
        );

        self.gpu = Some(GpuResources {
            instance,
            surface,
            adapter,
            device,
            config,
            surface_dirty: true,
        });
        self.gpu_content = Some(shared_gpu);
        self.shell = Some(shell);
        self.initial_present_pending = true;
        self.accessibility = accessibility;
        self.window = Some(Arc::clone(&window));
        self.display_link = objc2::MainThreadMarker::new().map(|mtm| {
            let proxy = self.event_proxy.clone();
            super::display_link::FramePacer::new(mtm, Box::new(move || proxy.wake_up()))
        });
        super::scene::hold_window(Arc::clone(&window));
        window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if window_id != window.id() {
            return;
        }

        match event {
            WindowEvent::SurfaceResized(size) if size.width > 0 && size.height > 0 => {
                self.reconfigure(size.width, size.height, window.scale_factor());
                self.refresh_environment(&window);
                window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                let size = window.surface_size();
                self.reconfigure(size.width, size.height, window.scale_factor());
                self.refresh_environment(&window);
                window.request_redraw();
            }
            WindowEvent::PointerMoved {
                position, source, ..
            } => {
                let logical = self.platform.pointer_position(position);
                let finger = source_finger(&source);
                let sample = touch_sample(self.touch_clock.as_deref(), finger, logical);
                if let Some(shell) = self.shell.as_mut() {
                    shell.set_pointer_source(pointer_source_from_winit(&source));
                    if self.touch_router.moved(shell, finger, sample) {
                        self.touch_moved = true;
                        self.set_frame_pacing(super::display_link::FrameRateMode::DisplayMax);
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::PointerButton {
                state,
                position,
                button,
                ..
            } => {
                if state == ElementState::Released {
                    self.touch_moved = false;
                }
                let button = super::touch_clock::heard(self.touch_clock.as_deref(), button);
                if self.pointer_button(state, position, &button) {
                    window.request_redraw();
                }
            }
            WindowEvent::PointerLeft { position, kind, .. } => {
                self.touch_moved = false;
                let logical = position.map(|position| {
                    let point = self.platform.pointer_position(position);
                    (point.x, point.y)
                });
                if let Some(shell) = self.shell.as_mut()
                    && self.touch_router.cancel(shell, kind_finger(&kind), logical)
                {
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.redraw();
                self.schedule_wake(event_loop);
            }
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::Occluded(occluded) => self.handle_occlusion(&window, occluded),
            _ => {}
        }
    }
}

impl<F: FnMut() + 'static> Drop for IosApp<F> {
    fn drop(&mut self) {
        advance_lifecycle(LifecycleState::Destroyed);
    }
}

fn sync_ime_with_shell(shell: &mut AppShell<WgpuRenderer>) {
    for op in super::keyboard::take_ime_ops() {
        match op {
            super::keyboard::ImeOp::Replace(start, end, text) => {
                shell.on_ime_set_selection(start, end);
                shell.on_paste(&text);
            }
            super::keyboard::ImeOp::SetSelection(start, end) => {
                shell.on_ime_set_selection(start, end);
            }
            super::keyboard::ImeOp::Action => {
                shell.on_ime_action(cranpose_ui::ImeAction::Default);
            }
            super::keyboard::ImeOp::Key(event) => {
                shell.on_key_event(&event);
            }
        }
    }
    if let Some(state) = shell.ime_editor_state() {
        super::keyboard::set_mirror(state);
    }
    if let Some(geom) = shell.ime_caret_geometry() {
        super::keyboard::set_caret_geometry(geom);
    }
}

fn install_ios_wakers(shell: &mut AppShell<WgpuRenderer>, event_proxy: &EventLoopProxy) {
    let waker_proxy = event_proxy.clone();
    shell.set_frame_waker(move || waker_proxy.wake_up());

    let keyboard_proxy = event_proxy.clone();
    super::keyboard::set_wake(Box::new(move || keyboard_proxy.wake_up()));
}

fn hold_off_screen_surface(gpu: &mut GpuResources) -> bool {
    if !super::background::app_is_off_screen() {
        return false;
    }
    gpu.surface.forget_presented_images();
    gpu.surface_dirty = true;
    true
}

// UIKit puts the app in the background (`occluded`) or brings it back to
// the foreground, where it waits inactive until UIKit makes it active.
fn follow_occlusion(occluded: bool) {
    if occluded {
        advance_lifecycle(LifecycleState::Stopped);
    } else if !current_lifecycle_state().is_at_least(LifecycleState::Started) {
        // The person may have changed the app's settings meanwhile.
        super::notifier::refresh_allowed();
        advance_lifecycle(LifecycleState::Started);
    }
}

fn safe_area_insets(window: &Arc<dyn Window>) -> EdgeInsets {
    let insets = window.safe_area();
    let scale = window.scale_factor().max(f64::EPSILON);
    EdgeInsets::from_components(
        (insets.left as f64 / scale) as f32,
        (insets.top as f64 / scale) as f32,
        (insets.right as f64 / scale) as f32,
        (insets.bottom as f64 / scale) as f32,
    )
}

// The device the iOS app opens on `adapter`, at launch and after a loss.
fn request_ios_device(adapter: &wgpu::Adapter) -> OpenedDevice {
    pollster::block_on(adapter.request_device(&ios_device_descriptor(adapter)))
}

pub(crate) fn ios_device_descriptor(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    crate::gpu_limits::device_descriptor(
        "Cranpose iOS Device",
        cranpose_render_wgpu::optional_device_features(adapter),
        crate::gpu_limits::mobile_device_limits(adapter.limits()),
    )
}

pub(crate) fn ios_surface_config(
    surface: &wgpu::Surface<'static>,
    adapter: &wgpu::Adapter,
    width: u32,
    height: u32,
) -> Result<wgpu::SurfaceConfiguration, LaunchError> {
    ios_surface_config_with_latency(surface, adapter, width, height, 2)
}

pub(crate) fn ios_surface_config_with_latency(
    surface: &wgpu::Surface<'static>,
    adapter: &wgpu::Adapter,
    width: u32,
    height: u32,
    desired_maximum_frame_latency: u32,
) -> Result<wgpu::SurfaceConfiguration, LaunchError> {
    let caps = surface.get_capabilities(adapter);
    let format = crate::surface_format::select_display_surface_format(&caps.formats)
        .ok_or(LaunchError::NoSurfaceFormat)?;
    let alpha_mode = caps
        .alpha_modes
        .first()
        .copied()
        .ok_or(LaunchError::NoSurfaceAlphaMode)?;
    let present_mode = crate::present_mode::select_present_mode(&caps);
    Ok(crate::wgpu_surface::root_surface_config(
        &caps,
        format,
        (width, height),
        present_mode,
        alpha_mode,
        desired_maximum_frame_latency,
    ))
}

/// Runs a Cranpose application on iOS, blocking for the lifetime of the app.
///
/// Called by [`crate::AppLauncher::try_run`] on iOS.
pub fn try_run(settings: AppSettings, content: impl FnMut() + 'static) -> Result<(), LaunchError> {
    let gpu_start = GpuStart::open(request_ios_device);
    crate::apple::mobile::init_logging();
    super::file_picker::register();
    super::uri_handler::register();
    super::share_sheet::register();
    super::image_picker::register();
    super::notifier::register();
    super::haptics::register();
    settings.capabilities.start(crate::capabilities::LAUNCH);
    super::app_info::register();
    super::device_info::register();
    crate::apple::network::register();
    crate::process_info::install();
    super::background::register();
    super::downloads::register();
    #[cfg(feature = "storage-space")]
    super::storage::register();
    super::writable_folder::register();
    super::media::register();
    super::host::register();
    super::bundled_assets::register();
    cranpose_services::enable_default_github_app_updater();
    #[cfg(feature = "storekit")]
    cranpose_storekit::register();
    settings.start_process();

    super::scene::register_class();

    let event_loop = EventLoop::builder()
        .build()
        .map_err(LaunchError::EventLoopCreate)?;
    event_loop.set_control_flow(ControlFlow::Wait);

    let event_proxy = event_loop.create_proxy();
    let launch_error = Rc::new(RefCell::new(None));
    let app = IosApp::new(
        settings,
        content,
        event_proxy,
        Rc::clone(&launch_error),
        gpu_start,
    );
    let run_result = event_loop.run_app(app);

    if let Some(error) = launch_error.borrow_mut().take() {
        return Err(error);
    }
    run_result.map_err(LaunchError::EventLoopRun)
}
