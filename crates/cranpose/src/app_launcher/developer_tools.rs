use cranpose_app_shell::DevOptions;
#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
use cranpose_app_shell::FramePacingMode;

use super::{AppLauncher, LauncherFonts};
#[cfg(cranpose_platform_shell)]
use crate::platform_shell::PlatformShell;

#[cfg(test)]
#[path = "../tests/inspector_settings.rs"]
mod inspector_settings_tests;

// The developer inspector and the development overlay of an app. The builder
// method of a tool names the call that sets the tool up, so an app that
// leaves the method out carries none of the tool's code.
#[derive(Default)]
pub(crate) struct DeveloperTools {
    // `None` shows the inspector in debug builds.
    inspector: Option<bool>,
    #[cfg(cranpose_platform_shell)]
    install_inspector: Option<fn(&mut PlatformShell)>,
    #[cfg_attr(
        not(any(
            all(feature = "desktop-shell", feature = "renderer-wgpu"),
            cranpose_web_runtime
        )),
        allow(dead_code, reason = "phones draw no overlay")
    )]
    options: DevOptions,
    #[cfg(cranpose_web_runtime)]
    set_options: Option<fn(&mut PlatformShell, DevOptions)>,
}

impl DeveloperTools {
    // A robot sees the app alone, unless the app asked for the inspector.
    #[cfg(all(
        feature = "desktop-shell",
        feature = "robot",
        feature = "renderer-wgpu"
    ))]
    pub(super) fn robot_attached(&mut self) {
        self.inspector.get_or_insert(false);
    }

    #[cfg_attr(
        not(cranpose_platform_shell),
        allow(dead_code, reason = "a platform's window shows the inspector")
    )]
    fn shows_inspector(&self) -> bool {
        self.inspector.unwrap_or(cfg!(debug_assertions))
    }

    // Gives the shell of a window the tools that the app turned on.
    #[cfg(cranpose_platform_shell)]
    pub(crate) fn install(&self, shell: &mut PlatformShell) {
        #[cfg(cranpose_web_runtime)]
        if let Some(set_options) = self.set_options {
            set_options(shell, self.options.clone());
        }
        if !self.shows_inspector() {
            return;
        }
        if cfg!(debug_assertions) {
            crate::accessibility::install_inspector(shell);
        } else if let Some(install) = self.install_inspector {
            install(shell);
        }
    }

    // The overlay's options for a window with the frame pacing `mode`.
    #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
    pub(crate) fn overlay_options(&self, mode: FramePacingMode) -> DevOptions {
        DevOptions {
            frame_pacing_mode: mode,
            ..self.options.clone()
        }
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl<Fonts: LauncherFonts> AppLauncher<Fonts> {
    /// Enables the developer inspector independently of application semantics.
    ///
    /// Enabled by default in debug builds and disabled in release builds.
    /// Robot drivers default to disabled; this override wins in either builder order.
    /// Open it with the floating Inspector control; drag the control or panel title to move it.
    pub fn with_developer_inspector(mut self, enabled: bool) -> Self {
        self.settings.developer_tools.inspector = Some(enabled);
        #[cfg(cranpose_platform_shell)]
        {
            self.settings.developer_tools.install_inspector =
                Some(crate::accessibility::install_inspector);
        }
        self
    }

    /// Enable FPS counter overlay on desktop and web.
    ///
    /// When enabled, displays a real-time FPS counter in the top-right corner.
    /// This is rendered directly by the renderer (not via composition) so it
    /// doesn't affect performance measurements. A viewport too narrow for the
    /// whole line shows fewer fields, the frame rate and frame work last.
    /// Android and iOS do not draw the overlay.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use cranpose::AppLauncher;
    ///
    /// #[cfg(all(
    ///     feature = "desktop-shell",
    ///     feature = "renderer-wgpu",
    ///     not(target_os = "android")
    /// ))]
    /// {
    ///     AppLauncher::new()
    ///         .with_title("My App")
    ///         .with_fps_counter(true)
    ///         .run(|| {
    ///             // Your composable UI here
    ///         });
    /// }
    /// ```
    pub fn with_fps_counter(mut self, enabled: bool) -> Self {
        self.settings.developer_tools.options.fps_counter = enabled;
        #[cfg(cranpose_web_runtime)]
        {
            self.settings.developer_tools.set_options = Some(PlatformShell::set_dev_options);
        }
        self
    }

    /// Set the initial desktop frame pacing mode.
    ///
    /// This controls whether the desktop surface uses vsync or no-vsync presentation and,
    /// for hard caps, limits redraw scheduling to the requested frame rate.
    #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
    pub fn with_frame_pacing_mode(mut self, mode: FramePacingMode) -> Self {
        self.settings.frame_pacing_mode = mode;
        self.settings.frame_pacing_explicit = true;
        self
    }

    /// Set the initial desktop frame pacing mode.
    #[cfg(not(all(feature = "desktop-shell", feature = "renderer-wgpu")))]
    pub fn with_frame_pacing_mode(self, mode: cranpose_app_shell::FramePacingMode) -> Self {
        let _ = mode;
        self
    }

    /// Enable clickable frame pacing controls in the desktop development overlay.
    ///
    /// Enabling the controls also enables the FPS overlay because the controls are rendered
    /// as part of that overlay.
    #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
    pub fn with_frame_pacing_controls(mut self, enabled: bool) -> Self {
        self.settings.developer_tools.options.frame_pacing_controls = enabled;
        if enabled {
            self.settings.developer_tools.options.fps_counter = true;
        }
        self
    }

    /// Enable clickable frame pacing controls in the desktop development overlay.
    #[cfg(not(all(feature = "desktop-shell", feature = "renderer-wgpu")))]
    pub fn with_frame_pacing_controls(self, enabled: bool) -> Self {
        let _ = enabled;
        self
    }
}
