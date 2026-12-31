//! Code a desktop app runs on the shell's main thread. It sees each window's
//! raw handles as the window opens and runs before the event loop waits, so
//! a tray icon, a native menu or another platform integration the shell does
//! not provide attaches without forking the shell.

use std::sync::Arc;

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
use winit::event_loop::EventLoopProxy;

/// Names a desktop window while it is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DesktopWindowId {
    /// The app's primary window.
    Primary,
    /// A window that [`WindowModifierExt::window`](crate::WindowModifierExt::window)
    /// opens, by the node that carries the modifier.
    Native(cranpose_core::NodeId),
}

/// A window of a desktop app, as a [`DesktopIntegration`] call sees it. Its
/// raw handles are valid for that call.
pub struct DesktopWindow<'w> {
    id: DesktopWindowId,
    window: &'w dyn winit::window::Window,
}

impl DesktopWindow<'_> {
    /// Which window this is.
    pub fn id(&self) -> DesktopWindowId {
        self.id
    }
}

impl HasWindowHandle for DesktopWindow<'_> {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        self.window.window_handle()
    }
}

impl HasDisplayHandle for DesktopWindow<'_> {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.window.display_handle()
    }
}

/// Wakes the desktop event loop from any thread, so that it calls
/// [`DesktopIntegration::about_to_wait`] again: for event sources that do
/// not wake it themselves.
#[derive(Clone)]
pub struct DesktopWaker {
    proxy: EventLoopProxy,
}

impl DesktopWaker {
    /// Wakes the event loop.
    pub fn wake(&self) {
        self.proxy.wake_up();
    }
}

/// What a [`DesktopIntegration`] can do during a call.
pub struct DesktopIntegrationContext<'a> {
    app: &'a mut AppShell<WgpuRenderer>,
    proxy: &'a EventLoopProxy,
}

impl DesktopIntegrationContext<'_> {
    /// Runs `update` as an event handler runs: in the app's context and a
    /// mutable snapshot, so it may write state, and the app draws the frame
    /// the change asks for. Fails when the snapshot does not apply.
    pub fn update<T>(&mut self, update: impl FnOnce() -> T) -> Result<T, &'static str> {
        run_as_event_handler(self.app, self.proxy, update)
    }

    /// A waker for the event loop, which may move to another thread.
    pub fn waker(&self) -> DesktopWaker {
        DesktopWaker {
            proxy: self.proxy.clone(),
        }
    }
}

/// Runs `update` as an event handler runs: in the app's context and a mutable
/// snapshot, then asks for the frame the change needs.
pub(crate) fn run_as_event_handler<T>(
    app: &mut AppShell<WgpuRenderer>,
    proxy: &EventLoopProxy,
    update: impl FnOnce() -> T,
) -> Result<T, &'static str> {
    let _event_handler = cranpose_core::enter_event_handler_scope();
    let result = app
        .app_context()
        .enter(|| cranpose_core::run_in_mutable_snapshot(update));
    app.mark_dirty();
    proxy.wake_up();
    result
}

/// Code a desktop app runs on the shell's main thread, given to
/// [`AppLauncher::with_desktop_integration`](crate::AppLauncher::with_desktop_integration).
/// Every call does nothing by default.
pub trait DesktopIntegration: 'static {
    /// `window` opened: the primary window first, then each window that
    /// [`WindowModifierExt::window`](crate::WindowModifierExt::window) opens.
    fn window_opened(
        &mut self,
        window: &DesktopWindow<'_>,
        context: &mut DesktopIntegrationContext<'_>,
    ) {
        let _ = (window, context);
    }

    /// The native window `id` closed.
    fn window_closed(&mut self, id: DesktopWindowId, context: &mut DesktopIntegrationContext<'_>) {
        let _ = (id, context);
    }

    /// The event loop is about to wait for events. Take the events of the
    /// integration's own sources here, such as a tray icon's clicks.
    fn about_to_wait(&mut self, context: &mut DesktopIntegrationContext<'_>) {
        let _ = context;
    }
}

/// The app's own integration, if it has one, and its system media controls.
#[derive(Default)]
pub(crate) struct Integration {
    app: Option<Box<dyn DesktopIntegration>>,
    #[cfg(feature = "video")]
    player_display: super::player_display::DesktopPlayerDisplay,
    #[cfg(all(
        feature = "media-backend",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    ))]
    media: super::media_controls::MediaControls,
}

impl Integration {
    pub(crate) fn new(integration: Option<Box<dyn DesktopIntegration>>) -> Self {
        Self {
            app: integration,
            #[cfg(feature = "video")]
            player_display: super::player_display::DesktopPlayerDisplay::default(),
            #[cfg(all(
                feature = "media-backend",
                any(target_os = "linux", target_os = "macos", target_os = "windows")
            ))]
            media: super::media_controls::MediaControls::default(),
        }
    }

    pub(crate) fn window_opened(
        &mut self,
        id: DesktopWindowId,
        window: &Arc<dyn winit::window::Window>,
        app: &mut AppShell<WgpuRenderer>,
        proxy: &EventLoopProxy,
    ) {
        // The displays are read through the primary window, which lives as
        // long as the app.
        if id == DesktopWindowId::Primary {
            super::screens::register(Arc::clone(window));
            #[cfg(feature = "video")]
            self.player_display
                .register(Arc::clone(window), proxy.clone());
        }
        let window = window.as_ref();
        #[cfg(all(
            feature = "media-backend",
            any(target_os = "linux", target_os = "macos", target_os = "windows")
        ))]
        self.media.window_opened(
            id,
            window,
            DesktopWaker {
                proxy: proxy.clone(),
            },
        );
        if let Some(integration) = &mut self.app {
            let window = DesktopWindow { id, window };
            integration.window_opened(&window, &mut DesktopIntegrationContext { app, proxy });
        }
    }

    pub(crate) fn window_closed(
        &mut self,
        id: DesktopWindowId,
        app: &mut AppShell<WgpuRenderer>,
        proxy: &EventLoopProxy,
    ) {
        #[cfg(feature = "video")]
        if id == DesktopWindowId::Primary {
            self.player_display.unregister();
        }
        #[cfg(all(
            feature = "media-backend",
            any(target_os = "linux", target_os = "macos", target_os = "windows")
        ))]
        self.media.window_closed(id);
        if let Some(integration) = &mut self.app {
            integration.window_closed(id, &mut DesktopIntegrationContext { app, proxy });
        }
    }

    pub(crate) fn about_to_wait(
        &mut self,
        app: &mut AppShell<WgpuRenderer>,
        proxy: &EventLoopProxy,
        _scale_factor: f64,
    ) {
        #[cfg(feature = "video")]
        self.player_display.about_to_wait(_scale_factor);
        #[cfg(all(
            feature = "media-backend",
            any(target_os = "linux", target_os = "macos", target_os = "windows")
        ))]
        self.media.about_to_wait();
        if let Some(integration) = &mut self.app {
            integration.about_to_wait(&mut DesktopIntegrationContext { app, proxy });
        }
    }
}
