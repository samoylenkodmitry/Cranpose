use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::Duration;

use cranpose_app_shell::AppShell;
use cranpose_render_common::Renderer;
use cranpose_render_wgpu::{GpuTarget, WgpuRenderer, WgpuTextSystem};
#[cfg(target_os = "linux")]
use winit::dpi::PhysicalPosition;
use winit::{event::WindowEvent, window::Window};

use super::{
    App, native_window_surface_origin,
    present_choice::{FrameDriver, PresentChoice, PresentMode},
};
#[cfg(target_os = "linux")]
use crate::desktop::accessibility_options::OptionsSource;
use crate::{
    desktop::{
        accessibility::DesktopAccessibilityBridge, accessibility_options::OptionsProbe,
        x11_window_client::NativeWindowPlatformProbe,
    },
    wgpu_surface::present_initial_placeholder_frame,
};

#[cfg(target_os = "linux")]
const THEME_PROBE_WAIT: Duration = Duration::from_millis(200);

// One-shot startup work deferred until the primary window finishes Frame 0
// (or starts with no visible primary frame to present).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PostFrame0 {
    #[default]
    Pending,
    Done,
}

// Tracks whether the primary window's screen origin needs to be synced into
// `AppShell` before dispatching a pointer event or creating a native window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PrimaryScreenOrigin {
    #[default]
    Dirty,
    Synced,
}

impl PrimaryScreenOrigin {
    pub(super) fn mark_dirty(&mut self) {
        *self = Self::Dirty;
    }

    pub(super) fn sync_if_dirty(
        &mut self,
        platform_probe: &NativeWindowPlatformProbe,
        window: &Arc<dyn Window>,
        app: &mut AppShell<WgpuRenderer>,
    ) {
        if *self == Self::Dirty {
            app.set_screen_origin(native_window_surface_origin(platform_probe, window));
            *self = Self::Synced;
        }
    }
}

// Whether a newly constructed desktop renderer refreshes its GPU memory budget
// immediately or starts at `DEFAULT_BUDGET_BYTES` for post-Frame-0 refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BudgetInit {
    Default,
    Refresh,
}

pub(super) fn wgpu_renderer(
    text_system: WgpuTextSystem,
    scale_factor: f64,
    on_device_lost: cranpose_render_wgpu::DeviceLostHandler,
    target: GpuTarget,
    budget: BudgetInit,
) -> WgpuRenderer {
    let mut renderer = match budget {
        BudgetInit::Default => crate::gpu_memory_budget::with_text_default_budget(text_system),
        BudgetInit::Refresh => crate::gpu_memory_budget::with_text(text_system),
    };
    renderer.set_root_scale(scale_factor as f32);
    renderer.set_device_lost_handler(on_device_lost);
    renderer.init_gpu(target);
    renderer
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LaunchVisibility {
    Headless,
    Visible,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaceholderDisplay {
    #[cfg_attr(
        not(all(target_os = "linux", not(target_arch = "wasm32"))),
        allow(dead_code, reason = "only Linux constructs the Wayland variant")
    )]
    Wayland,
    Other,
}

fn needs_initial_placeholder_frame(
    visibility: LaunchVisibility,
    display: PlaceholderDisplay,
    mode: PresentMode,
) -> bool {
    if visibility == LaunchVisibility::Headless {
        return false;
    }
    if mode == PresentMode::Thread {
        return true;
    }
    display != PlaceholderDisplay::Wayland
}

fn placeholder_display(window: &dyn Window) -> PlaceholderDisplay {
    #[cfg(all(target_os = "linux", not(target_arch = "wasm32")))]
    {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if matches!(
            window.window_handle().ok().map(|handle| handle.as_raw()),
            Some(RawWindowHandle::Wayland(_))
        ) {
            return PlaceholderDisplay::Wayland;
        }
    }
    let _ = window;
    PlaceholderDisplay::Other
}

// Seeds the platform theme before Frame 0 composition from the already-running
// Linux GNOME `OptionsProbe` when neither the window nor environment overrides
// supplied a theme. Never guesses `Light`: when GNOME has no theme, delegates
// to the Linux fallback (`kreadconfig6`/`kreadconfig5` -> `Light`).
pub(super) fn seed_theme_from_probe_with(
    platform_env: &crate::platform_env::PlatformEnvironment,
    probe: &mut OptionsProbe,
) {
    if cranpose_services::known_system_theme().is_some()
        || cranpose_services::theme::env_system_theme().is_some()
    {
        return;
    }
    #[cfg(target_os = "linux")]
    if probe.source() == OptionsSource::System
        && let Some(outcome) = probe.wait_ready(THEME_PROBE_WAIT)
    {
        if let Some(theme) = outcome.theme {
            platform_env.set_system_theme(theme);
        } else {
            cranpose_services::theme::resolve_linux_fallback_system_theme();
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (platform_env, probe);
}

pub(super) fn native_window_renderer(
    context: &super::DesktopGpuContext,
    scale_factor: f64,
    on_device_lost: cranpose_render_wgpu::DeviceLostHandler,
    surface_format: wgpu::TextureFormat,
) -> WgpuRenderer {
    wgpu_renderer(
        context.text_system.clone(),
        scale_factor,
        on_device_lost,
        GpuTarget::on_adapter(
            &context.gpu.adapter,
            Arc::clone(&context.gpu.device),
            Arc::clone(&context.gpu.queue),
            crate::surface_format::display_surface_view_format(surface_format),
        ),
        BudgetInit::Refresh,
    )
}

#[cfg(feature = "robot")]
pub(super) struct PrimaryOriginSync<'a> {
    pub(super) origin: &'a mut PrimaryScreenOrigin,
    pub(super) probe: &'a NativeWindowPlatformProbe,
}

#[cfg(feature = "robot")]
impl PrimaryOriginSync<'_> {
    pub(super) fn sync_for_robot_command(
        &mut self,
        command: &crate::robot::RobotCommand,
        window: &Arc<dyn Window>,
        app: &mut AppShell<WgpuRenderer>,
    ) {
        use crate::robot::RobotCommand;
        if matches!(
            command,
            RobotCommand::Click { .. }
                | RobotCommand::MoveTo { .. }
                | RobotCommand::MouseDown(..)
                | RobotCommand::MouseUp(..)
                | RobotCommand::MouseScroll { .. }
                | RobotCommand::TouchDown { .. }
                | RobotCommand::TouchMove { .. }
                | RobotCommand::TouchUp { .. }
                | RobotCommand::TimedSwipe(..)
                | RobotCommand::MouseScrollAndWaitForFrame { .. }
                | RobotCommand::MouseScrollSequenceAndWaitForFrames { .. }
                | RobotCommand::TouchMoveAndWaitForFrame { .. }
                | RobotCommand::CaptureInteractionKeyframes { .. }
        ) {
            self.origin.sync_if_dirty(self.probe, window, app);
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "post-frame-0 startup work in its module"
)]
impl App {
    pub(super) fn handle_primary_origin_event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.primary_screen_origin.mark_dirty();
            }
            WindowEvent::PointerMoved { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::PointerButton { .. } => {
                if let (Some(window), Some(app)) = (self.window.as_ref(), self.app.as_mut()) {
                    self.primary_screen_origin.sync_if_dirty(
                        &self.native_window_platform_probe,
                        window,
                        app,
                    );
                }
            }
            _ => {}
        }
    }

    pub(super) fn primary_frame_driver(&self) -> FrameDriver {
        match (self.settings.headless, self.robot.drives()) {
            (true, _) => FrameDriver::Headless,
            (false, true) => FrameDriver::Robot,
            (false, false) => FrameDriver::User,
        }
    }

    pub(super) fn present_initial_placeholder_if_needed(
        &self,
        window: &dyn Window,
        surface: &wgpu::Surface<'_>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) {
        let visibility = if self.settings.headless {
            LaunchVisibility::Headless
        } else {
            LaunchVisibility::Visible
        };
        let mode = PresentChoice::new(self.primary_frame_driver()).start();
        if needs_initial_placeholder_frame(visibility, placeholder_display(window), mode) {
            present_initial_placeholder_frame(
                surface,
                device,
                queue,
                format,
                "primary window initial present",
            );
        }
    }

    pub(super) fn init_primary_accessibility(
        &mut self,
        window: &dyn Window,
        app: &mut AppShell<WgpuRenderer>,
        probe: OptionsProbe,
    ) -> Option<DesktopAccessibilityBridge> {
        #[cfg(target_os = "linux")]
        {
            let _ = (window, app);
            self.options_probe = Some(probe);
            None
        }
        #[cfg(not(target_os = "linux"))]
        {
            let mut accessibility =
                DesktopAccessibilityBridge::new(window, self.event_proxy.clone(), probe);
            accessibility.sync(app);
            Some(accessibility)
        }
    }

    pub(super) fn run_post_frame0(&mut self) {
        if self.post_frame0 == PostFrame0::Done || self.primary_initial_present_pending {
            return;
        }
        let (Some(window), Some(app)) = (self.window.as_ref(), self.app.as_mut()) else {
            return;
        };
        self.post_frame0 = PostFrame0::Done;
        crate::gpu_memory_budget::refresh(app.renderer());
        #[cfg(target_os = "linux")]
        {
            if self.accessibility.is_none() {
                let source = Self::options_source(&self.robot);
                let probe = crate::desktop::accessibility::take_options_probe(
                    &mut self.options_probe,
                    &self.event_proxy,
                    source,
                );
                let mut bridge = DesktopAccessibilityBridge::new(
                    window.as_ref(),
                    self.event_proxy.clone(),
                    probe,
                );
                bridge.process_event(
                    window.as_ref(),
                    &WindowEvent::Moved(PhysicalPosition::new(0, 0)),
                );
                if window.has_focus() {
                    bridge.process_event(window.as_ref(), &WindowEvent::Focused(true));
                }
                bridge.sync(app);
                self.accessibility = Some(bridge);
            }
            crate::linux_network::register();
        }
        #[cfg(not(target_os = "linux"))]
        let _ = window;
    }

    pub(super) fn sync_primary_screen_origin_for(&mut self, app: &mut AppShell<WgpuRenderer>) {
        if let Some(window) = self.window.as_ref() {
            self.primary_screen_origin.sync_if_dirty(
                &self.native_window_platform_probe,
                window,
                app,
            );
        }
    }
}

#[cfg(test)]
#[path = "tests/post_frame0_tests.rs"]
mod tests;
