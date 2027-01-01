use std::marker::PhantomData;
#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
use std::path::PathBuf;

#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
use cranpose_app_shell::FramePacingMode;
use cranpose_render_common::{
    font_source::{ANDROID_SYSTEM_FONT_DIR, DEFAULT_SYSTEM_FAMILY_WEIGHTS, FontRegistry},
    text_fonts::TextFonts,
};
use cranpose_text::Typeface;
use cranpose_ui::{
    ImageBitmap, Size,
    text::{FontFamily, FontStyle},
};

use crate::capabilities::AppCapabilities;

mod android_gpu_backend;
mod android_overlay_window_options;
mod application_presence;
mod custom_cursor_size;
mod developer_tools;
mod font_config;
#[cfg(all(
    feature = "renderer-wgpu",
    any(feature = "desktop-shell", feature = "ios")
))]
mod launch_error;
mod launcher_fonts;

pub use android_gpu_backend::AndroidGpuBackend;
pub use android_overlay_window_options::AndroidOverlayWindowOptions;
pub use application_presence::ApplicationPresence;
pub use custom_cursor_size::CustomCursorSize;
pub(crate) use developer_tools::DeveloperTools;
#[cfg(all(
    feature = "renderer-wgpu",
    any(feature = "desktop-shell", all(feature = "ios", target_os = "ios"))
))]
pub use launch_error::LaunchError;
#[cfg(all(
    feature = "renderer-wgpu",
    any(feature = "desktop-shell", feature = "ios")
))]
pub(crate) use launch_error::exit_after_launch_error;
#[cfg(all(
    feature = "renderer-wgpu",
    any(feature = "desktop-shell", all(feature = "ios", target_os = "ios"))
))]
pub(crate) use launch_error::run_winit_app;
pub use launcher_fonts::{AppFonts, DefaultFont, LauncherFonts};

#[cfg(test)]
#[path = "tests/window_icon_settings.rs"]
mod window_icon_settings_tests;

#[cfg(test)]
#[path = "tests/custom_cursor_size_settings.rs"]
mod custom_cursor_size_settings_tests;

/// Configuration for application settings.
pub struct AppSettings {
    /// Window title (desktop) / app name (mobile)
    pub window_title: String,
    /// The id every framework-owned storage path is scoped by.
    ///
    /// Android and iOS take it from what the platform packaged; a desktop or
    /// web build states it here. Left unset, the desktop backend derives one
    /// from the executable name, which is right for a development build and
    /// wrong for a shipped one.
    pub application_id: Option<String>,
    /// What this application declared it asks of a device.
    ///
    /// The same declaration the platform builds read, so a service can answer
    /// on every platform without each one keeping its own list.
    pub capabilities: AppCapabilities,
    /// Desktop only: the picture every window the application opens carries.
    ///
    /// Windows shows it in the title bar, the taskbar and the task switcher,
    /// and Linux desktops show it in their panels and switchers. macOS,
    /// Android, iOS and the web take the application's icon from what the
    /// platform packaged and ignore this field.
    pub window_icon: Option<ImageBitmap>,
    /// Initial window width in logical pixels.
    pub initial_width: u32,
    /// Initial window height in logical pixels.
    pub initial_height: u32,
    /// Whether the initial size was explicitly supplied by the app.
    pub initial_size_explicit: bool,
    /// Desktop only: keep the primary window the size of what it lays out.
    pub primary_wraps_content: bool,
    /// Web only: give the canvas the full browser viewport instead of the box
    /// the host page lays it out in.
    ///
    /// The default leaves the canvas box to the page's own stylesheet, so a
    /// canvas nested in a phone frame, a card or any clipping container keeps
    /// the size that container gives it. An app that owns the whole page opts
    /// in here and the canvas fills the dynamic viewport, tracking the browser
    /// window as it resizes; other platforms ignore this field.
    pub web_fill_viewport: bool,
    /// Web only: build the accessibility mirror from the first frame.
    ///
    /// By default a web app builds no semantics and no mirror. The page holds
    /// one button, "Enable accessibility", that a screen reader finds first,
    /// and the mirror is built when a reader presses it, as Flutter's web
    /// engine does. An app whose readers should not have to press it sets
    /// this, at the cost of the mirror on every page load; other platforms
    /// ignore this field.
    pub web_accessibility_on_start: bool,
    /// Desktop and web: how big an app's own cursor images appear when the
    /// person has enlarged the system pointer.
    ///
    /// Left at [`CustomCursorSize::FollowSystem`], they grow with it, as the
    /// standard cursors do. An app whose cursors are pixel art drawn at an exact
    /// size can ask for [`CustomCursorSize::AsDrawn`] instead; on the web the
    /// page then draws such a cursor itself, since a browser leaves the size
    /// of a CSS cursor to the system.
    pub custom_cursor_size: CustomCursorSize,
    /// Desktop only: whether the application shows in the Dock and ends
    /// with its last window. See [`ApplicationPresence`].
    pub presence: ApplicationPresence,
    /// Fonts loaded for text rendering (ordered: primary first, fallbacks last).
    pub fonts: Option<&'static [&'static [u8]]>,
    /// App-supplied font families, already read and parsed.
    ///
    /// This is where fonts that are not compiled into the binary live: files on
    /// disk, platform system fonts, APK assets. Faces registered here carry the
    /// `FontFamily` an app names them by, so a `TextStyle` asking for that
    /// family resolves to them for both measurement and drawing.
    pub font_registry: FontRegistry,
    /// Whether to register the platform's generic families on Android
    /// (default: false).
    pub android_system_fonts: bool,
    /// Whether to lazily load platform fallback fonts when a text run contains
    /// characters missing from the app's own typefaces (default: false).
    #[cfg(feature = "installed-fonts")]
    pub system_fallback_fonts: bool,
    pub(crate) default_face: fn() -> Option<Typeface>,
    /// Graphics API selected for the Android WGPU renderer.
    pub android_gpu_backend: AndroidGpuBackend,
    /// The tag this application's log lines carry.
    ///
    /// Android routes every log line through one tag, and `adb logcat -s
    /// <tag>` is how anyone reads them; an application that wants its own name
    /// there had to initialise the platform logger itself, before the framework
    /// did, and hope the ordering held. Naming it here removes both the
    /// platform call and the race. Unset, lines carry `Cranpose`.
    pub log_tag: Option<String>,
    /// Runs once per process, before the first composition and whether or
    /// not a window ever opens. See [`AppLauncher::with_process_start`].
    pub process_start: Option<fn()>,
    /// Optional Android overlay surface configuration.
    pub android_overlay_window: Option<AndroidOverlayWindowOptions>,
    /// The board of the system keyboard. See [`AppLauncher::with_input_method`].
    pub input_method: Option<crate::input_method::InputMethod>,
    /// Run in headless mode (window hidden, for robot testing)
    ///
    /// When enabled, the window is created but not shown. This allows
    /// robot tests to run in parallel without cluttering the screen
    /// and enables CI environments without a display server.
    pub headless: bool,
    pub(crate) developer_tools: DeveloperTools,
    /// What code that renders with Cranpose's device needs from it beyond
    /// Cranpose's own requests. The desktop window, the web page and embedded
    /// views ask for it.
    #[cfg(feature = "renderer-wgpu")]
    pub gpu_requirements: crate::GpuRequirements,
    /// Initial desktop frame pacing mode.
    #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
    pub frame_pacing_mode: FramePacingMode,
    /// Whether the app chose a frame pacing mode explicitly. Installing a
    /// robot test driver lifts the vsync cap only when this is false.
    #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
    pub frame_pacing_explicit: bool,
    /// Optional test driver to control the application (robot testing)
    #[cfg(all(
        feature = "desktop-shell",
        feature = "robot",
        feature = "renderer-wgpu"
    ))]
    pub test_driver: Option<Box<dyn FnOnce(crate::Robot) + Send + 'static>>,
    /// Optional app-thread hook invoked by robot tests for deterministic state control.
    #[cfg(all(
        feature = "desktop-shell",
        feature = "robot",
        feature = "renderer-wgpu"
    ))]
    pub robot_app_hook: Option<Box<crate::RobotAppHook>>,
    /// Optional path to record input events to (for generating robot tests)
    #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
    pub record_to: Option<PathBuf>,
    /// Code the desktop shell runs on its main thread. See
    /// [`AppLauncher::with_desktop_integration`].
    #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
    pub desktop_integration: Option<Box<dyn crate::DesktopIntegration>>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            window_title: "Compose App".into(),
            application_id: None,
            capabilities: AppCapabilities::NONE,
            window_icon: None,
            initial_width: 800,
            initial_height: 600,
            initial_size_explicit: false,
            primary_wraps_content: false,
            web_fill_viewport: false,
            web_accessibility_on_start: false,
            custom_cursor_size: CustomCursorSize::FollowSystem,
            presence: ApplicationPresence::Regular,
            fonts: None,
            font_registry: FontRegistry::new(),
            android_system_fonts: false,
            #[cfg(feature = "installed-fonts")]
            system_fallback_fonts: false,
            default_face: || None,
            android_gpu_backend: AndroidGpuBackend::default(),
            log_tag: None,
            process_start: None,
            input_method: None,
            android_overlay_window: None,
            headless: false,
            developer_tools: DeveloperTools::default(),
            #[cfg(feature = "renderer-wgpu")]
            gpu_requirements: crate::GpuRequirements::default(),
            #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
            frame_pacing_mode: FramePacingMode::Vsync,
            #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
            frame_pacing_explicit: false,
            #[cfg(all(
                feature = "desktop-shell",
                feature = "robot",
                feature = "renderer-wgpu"
            ))]
            test_driver: None,
            #[cfg(all(
                feature = "desktop-shell",
                feature = "robot",
                feature = "renderer-wgpu"
            ))]
            robot_app_hook: None,
            #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
            record_to: None,
            #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
            desktop_integration: None,
        }
    }
}

impl AppSettings {
    /// Runs [`process_start`](Self::process_start), at most once per process.
    ///
    /// Every platform entry point calls it once its services are in place; a
    /// host that drives Cranpose itself calls it at the same point.
    pub fn start_process(&self) {
        static STARTED: std::sync::Once = std::sync::Once::new();
        if let Some(start) = self.process_start {
            STARTED.call_once(start);
        }
    }

    /// The fonts every platform entry point hands its renderer, which the
    /// app's text lays out and draws with.
    ///
    /// One definition so the platforms cannot drift: app-registered families
    /// first, then the static `with_fonts()` slices as unnamed fallbacks. A
    /// launcher the app gave no fonts serves the embedded default face.
    pub fn resolve_fonts(&self) -> TextFonts {
        let mut registry = self.font_registry.clone();
        if cfg!(target_os = "android") && self.android_system_fonts {
            for family in [
                FontFamily::SansSerif,
                FontFamily::Serif,
                FontFamily::Monospace,
            ] {
                if let Err(error) = registry.register_system_family(
                    ANDROID_SYSTEM_FONT_DIR,
                    &family,
                    DEFAULT_SYSTEM_FAMILY_WEIGHTS,
                ) {
                    log::warn!("android system font family {family:?} unavailable: {error}");
                }
            }
        }
        let mut faces = registry.into_typefaces(self.fonts.unwrap_or(&[]));
        if faces.is_empty() {
            match (self.default_face)() {
                Some(face) => faces.push(face),
                None => log::error!("no font, no text: leave with_fonts out"),
            }
        }
        log::info!(
            "Text fonts: {} face(s) [{}]",
            faces.len(),
            faces
                .iter()
                .map(|face| format!(
                    "{} {}{}",
                    face.family_names().first().map_or("?", String::as_str),
                    face.weight().value(),
                    if face.style() == FontStyle::Italic {
                        " italic"
                    } else {
                        ""
                    }
                ))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let fonts = TextFonts::new(faces);
        #[cfg(feature = "installed-fonts")]
        let fonts = if self.system_fallback_fonts {
            fonts.with_system_fallback()
        } else {
            fonts
        };
        fonts
    }
}

/// Platform-agnostic application launcher.
///
/// This builder provides a unified API for launching Compose applications
/// on different platforms (desktop, Android, Web) with proper inversion of control.
/// It abstracts away the differences between window creation, event loops,
/// and surface initialization.
///
/// # When to use
///
/// Use `AppLauncher` as the standard entry point for any Cranpose application.
/// It handles the boilerplate of:
/// -   Creating a window or attaching to a view.
/// -   Initializing the graphics context (WGPU instance, Surface, Adapter, Device).
/// -   Setting up the main event loop.
/// -   Bridging platform events to the Cranpose runtime.
///
/// # Example
///
/// ```no_run
/// use cranpose::AppLauncher;
///
/// // Desktop
/// #[cfg(all(
///     feature = "desktop-shell",
///     feature = "renderer-wgpu",
///     not(target_os = "android")
/// ))]
/// fn main() {
///     AppLauncher::new()
///         .with_title("My App")
///         .with_size(1024, 768)
///         .run(|| {
///             // Your composable UI here
///         });
/// }
///
/// // Android: the macro exports what the platform looks up, the activity's
/// // entry and the start of a process a service started.
/// cranpose::android_main! {
///     launcher: AppLauncher::new().with_title("My App"),
///     content: || {
///         // Your composable UI here
///     },
/// }
///
/// #[cfg(not(any(
///     all(
///         feature = "desktop-shell",
///         feature = "renderer-wgpu",
///         not(target_os = "android")
///     ),
///     all(feature = "android", target_os = "android")
/// )))]
/// fn main() {}
/// ```
///
/// # Fonts
///
/// A new launcher draws text in the framework's embedded face. Once any font
/// method runs, [`with_fonts`](Self::with_fonts), a family, face bytes, an asset
/// or system fonts, the launcher's type becomes `AppLauncher<AppFonts>`. Text
/// then draws only in the app's faces and the embedded 1.3 MiB face is not
/// linked into the binary. A function returning a launcher with fonts names
/// that type:
///
/// ```no_run
/// use cranpose::{AppFonts, AppLauncher};
///
/// fn launcher(fonts: &'static [&'static [u8]]) -> AppLauncher<AppFonts> {
///     AppLauncher::new().with_title("My App").with_fonts(fonts)
/// }
/// ```
pub struct AppLauncher<Fonts: LauncherFonts = DefaultFont> {
    pub(super) settings: AppSettings,
    fonts: PhantomData<Fonts>,
}

impl AppLauncher {
    /// Create a new application launcher with default settings.
    pub fn new() -> Self {
        Self {
            settings: AppSettings::default(),
            fonts: PhantomData,
        }
    }
}

impl<Fonts: LauncherFonts> AppLauncher<Fonts> {
    pub(super) fn supplying_fonts(self) -> AppLauncher<AppFonts> {
        AppLauncher {
            settings: self.settings,
            fonts: PhantomData,
        }
    }

    /// The settings and fonts of the launcher, for `GuestView::new` in a host with no application.
    #[cfg(any(test, feature = "renderer-wgpu", cranpose_web_runtime))]
    pub fn into_settings(self) -> AppSettings {
        AppSettings {
            default_face: Fonts::default_face,
            ..self.settings
        }
    }

    /// Creates content that draws into textures on another program's GPU
    /// device, such as a game engine's HUD, without starting an application.
    ///
    /// The host drives input, resizing and frames through the returned view.
    /// Uses the launcher's fonts.
    #[cfg(feature = "renderer-wgpu")]
    pub fn create_guest_view(
        self,
        gpu: &crate::GpuContext,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        density: f32,
        content: impl FnMut() + 'static,
    ) -> Result<crate::GuestView, crate::GuestViewError> {
        crate::GuestView::new(
            &self.into_settings(),
            gpu,
            format,
            width,
            height,
            density,
            content,
        )
    }

    /// Creates content inside a native host without starting an application.
    ///
    /// The host drives input, resizing and frames through the returned component.
    /// Uses the launcher's fonts; the native application supplies platform services.
    #[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
    pub fn create_embedded_view(
        self,
        width: u32,
        height: u32,
        density: f32,
        content: impl FnMut() + 'static,
    ) -> Result<crate::embedded_view::EmbeddedView, crate::embedded_view::EmbeddedViewError> {
        crate::embedded_view::EmbeddedView::new(
            &self.into_settings(),
            width,
            height,
            density,
            content,
        )
    }

    /// Set the window title.
    ///
    /// # Arguments
    ///
    /// * `title` - The string to display in the window title bar (Desktop/Web) or the activity label (Android).
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.settings.window_title = title.into();
        self
    }

    /// State what this application asks of a device.
    ///
    /// The value comes from the build script, through
    /// [`app_capabilities!`](crate::app_capabilities):
    ///
    /// ```ignore
    /// cranpose::app_capabilities!();
    ///
    /// AppLauncher::new().with_capabilities(&CAPABILITIES)
    /// ```
    ///
    /// The platform builds read the same declaration, so the permissions in the manifest and the
    /// answers a service gives at run time cannot drift apart.
    /// On Android, iOS and macOS an undeclared service has no platform code in the application. Its
    /// first call logs the line that the build script needs.
    #[must_use]
    pub fn with_capabilities(mut self, capabilities: &AppCapabilities) -> Self {
        self.settings.capabilities = *capabilities;
        self
    }

    /// The capabilities that `with_capabilities` stated.
    pub const fn capabilities(&self) -> &AppCapabilities {
        &self.settings.capabilities
    }

    /// Set the id every framework-owned storage path is scoped by.
    ///
    /// Use the same reverse-DNS identifier the app is packaged under, so a desktop build writes
    /// beside its own data rather than beside every other Cranpose application.
    ///
    /// # Arguments
    ///
    /// * `application_id` - for example `com.example.notes`.
    pub fn with_application_id(mut self, application_id: impl Into<String>) -> Self {
        self.settings.application_id = Some(application_id.into());
        self
    }

    /// Ask Cranpose's GPU device for what code rendering with it needs, such
    /// as a game engine drawing into textures the composition shows. The
    /// desktop window, the web page and embedded views ask for it.
    #[cfg(feature = "renderer-wgpu")]
    pub fn with_gpu_requirements(mut self, requirements: crate::GpuRequirements) -> Self {
        self.settings.gpu_requirements = requirements;
        self
    }

    /// Set the initial window size.
    ///
    /// Desktop uses this as the initial primary window size. Android applies
    /// it as a best-effort host-window request only when the activity starts
    /// in a multi-window mode (freeform / desktop windowing such as DeX);
    /// fullscreen activities ignore it and keep the display-sized,
    /// edge-to-edge surface, because shrinking the fullscreen window would
    /// leave uncovered (black) strips of display around the surface. Web
    /// ignores it: the canvas takes the box the host page lays it out in, or
    /// the viewport under [`Self::with_web_fill_viewport`].
    ///
    /// # Arguments
    ///
    /// * `width` - The initial width in logical pixels.
    /// * `height` - The initial height in logical pixels.
    pub fn with_size(mut self, width: u32, height: u32) -> Self {
        self.settings.initial_width = width;
        self.settings.initial_height = height;
        self.settings.initial_size_explicit = true;
        self
    }

    /// Desktop only: keep the primary window the size of what it lays out,
    /// measured after every update, so a window that holds a stack of panes
    /// is exactly that stack and shrinks when a pane leaves for a window of
    /// its own. The window keeps its top-left corner as it resizes. The
    /// initial size applies until the first layout; other platforms ignore
    /// this.
    pub fn with_window_wrapping_content(mut self) -> Self {
        self.settings.primary_wraps_content = true;
        self
    }

    /// Web only: size the canvas to the full browser viewport and keep it
    /// tracking that viewport's size as the window resizes, instead of taking
    /// the box the host page's stylesheet lays the canvas out in. Other
    /// platforms ignore this.
    pub fn with_web_fill_viewport(mut self, fill: bool) -> Self {
        self.settings.web_fill_viewport = fill;
        self
    }

    /// Web only: build the accessibility mirror from the first frame instead
    /// of when a screen reader presses the page's "Enable accessibility"
    /// button. Other platforms ignore this.
    pub fn with_web_accessibility_on_start(mut self, on: bool) -> Self {
        self.settings.web_accessibility_on_start = on;
        self
    }

    /// Desktop and web: how big the app's own cursor images appear when the
    /// person has enlarged the system pointer. See [`CustomCursorSize`].
    pub fn with_custom_cursor_size(mut self, size: CustomCursorSize) -> Self {
        self.settings.custom_cursor_size = size;
        self
    }

    /// Desktop only: how the application shows itself while it runs. See
    /// [`ApplicationPresence`].
    pub fn with_presence(mut self, presence: ApplicationPresence) -> Self {
        self.settings.presence = presence;
        self
    }

    /// The tag this application's log lines carry.
    ///
    /// Android routes every line through one tag and `adb logcat -s <tag>` is
    /// how anyone reads them. Naming it here means an application never
    /// initialises a platform logger of its own to get its name onto its lines.
    pub fn with_log_tag(mut self, tag: impl Into<String>) -> Self {
        self.settings.log_tag = Some(tag.into());
        self
    }

    /// Runs `start` once per process, after the platform services are in
    /// place and before the first composition.
    ///
    /// The system can start an application's process without a window: Android
    /// starts it when a paired watch sends a message, and iOS launches an app in
    /// the background when its watch app asks for it. Composable content does
    /// not run then, so what must answer without a screen, such as a
    /// [`cranpose_services::set_wearable_receiver`], is installed here. Work
    /// that costs memory or battery belongs where the first event arrives, not
    /// in `start`, since the process may have started for something else.
    pub fn with_process_start(mut self, start: fn()) -> Self {
        self.settings.process_start = Some(start);
        self
    }

    /// Makes the application a system keyboard whose board is `content`,
    /// `height` logical pixels tall on a screen of the given logical size.
    ///
    /// On Android the Gradle plugin's `input-method` service adds the
    /// keyboard to the system's list; the person enables it in the system's
    /// keyboard settings. The board types through
    /// [`local_input_connection`](crate::input_method::local_input_connection).
    pub fn with_input_method(mut self, content: fn(), height: fn(Size) -> f32) -> Self {
        self.settings.input_method = Some(crate::input_method::InputMethod::new(content, height));
        self
    }

    /// Desktop only: the picture every window the application opens carries,
    /// in the title bar, taskbar and task switcher of Windows and Linux.
    ///
    /// macOS, Android, iOS and the web take the application's icon from what
    /// the platform packaged and ignore it. A square picture of 64 to 256
    /// pixels a side reads well at every size those desktops draw it.
    pub fn with_window_icon(mut self, icon: ImageBitmap) -> Self {
        self.settings.window_icon = Some(icon);
        self
    }

    /// Desktop only: runs `integration` on the shell's main thread. It sees
    /// each window's raw handles as the window opens, and runs before the
    /// event loop waits, where it can take the events of its own sources and
    /// write state through [`DesktopIntegrationContext::update`](crate::DesktopIntegrationContext::update).
    /// A tray icon or a native menu from a crate such as `tray-icon` or
    /// `muda` attaches through it.
    #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
    pub fn with_desktop_integration(mut self, integration: impl crate::DesktopIntegration) -> Self {
        self.settings.desktop_integration = Some(Box::new(integration));
        self
    }

    /// Selects the Android graphics API. Other platforms ignore this setting.
    ///
    /// The default is Vulkan. OpenGL ES uses the same WGPU renderer through
    /// the device's GLES driver. Profiling overrides can replace this choice.
    pub fn with_android_gpu_backend(mut self, backend: AndroidGpuBackend) -> Self {
        self.settings.android_gpu_backend = backend;
        self
    }

    /// Render the Android root into a floating `TYPE_APPLICATION_OVERLAY` surface.
    ///
    /// This Android-only mode requires the host app to declare
    /// `android.permission.SYSTEM_ALERT_WINDOW`, include Cranpose's Android Java
    /// helper sources, and obtain overlay permission before launch. Other
    /// platforms ignore this setting and keep their normal primary surface.
    pub fn with_android_overlay_window(mut self, options: AndroidOverlayWindowOptions) -> Self {
        self.settings.android_overlay_window = Some(options);
        self
    }

    /// Enable headless mode for robot testing.
    ///
    /// When headless mode is enabled, the window is created but not shown.
    /// This allows robot tests to:
    /// - Run in parallel without windows overlapping or stealing focus
    /// - Run in CI environments without a display server (using Xvfb or similar)
    /// - Execute faster by skipping window decoration rendering
    ///
    /// Note: The app still creates a full WGPU surface for accurate rendering tests.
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
    ///     let launcher = AppLauncher::new()
    ///         .with_title("Robot Test")
    ///         .with_size(800, 600)
    ///         .with_headless(true);
    ///
    ///     #[cfg(feature = "robot")]
    ///     let launcher = launcher.with_test_driver(|robot| {
    ///         robot.wait_for_idle().unwrap();
    ///         robot.click(100.0, 100.0).unwrap();
    ///         robot.exit().unwrap();
    ///     });
    ///
    ///     launcher.run(|| {
    ///         // Your composable UI here
    ///     });
    /// }
    /// ```
    pub fn with_headless(mut self, headless: bool) -> Self {
        self.settings.headless = headless;
        self
    }

    /// Enable input recording mode.
    ///
    /// When enabled, all mouse and keyboard events are recorded with precise
    /// timestamps. On app exit, a robot test file is generated that can replay
    /// the exact interaction sequence.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use cranpose::AppLauncher;
    ///
    /// AppLauncher::new()
    ///     .with_title("My App")
    ///     .with_recording(".cranpose-tmp/my_test.rs")
    ///     .run(|| {
    ///         // Interact with the app, then close
    ///         // Recording is saved automatically
    ///     });
    /// ```
    #[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
    pub fn with_recording(mut self, path: impl Into<PathBuf>) -> Self {
        self.settings.record_to = Some(path.into());
        self
    }

    /// Set a test driver to control the application.
    ///
    /// The driver closure will be executed in a separate thread and receive a `Robot` instance
    /// for controlling the application programmatically.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use cranpose::AppLauncher;
    ///
    /// AppLauncher::new()
    ///     .with_title("Robot Test")
    ///     .with_size(800, 600)
    ///     .with_test_driver(|robot| {
    ///         robot.wait_for_idle().unwrap();
    ///         robot.click(100.0, 100.0).unwrap();
    ///         robot.exit().unwrap();
    ///     })
    ///     .run(|| {
    ///         // Your composable UI here
    ///     });
    /// ```
    #[cfg(all(
        feature = "desktop-shell",
        feature = "robot",
        feature = "renderer-wgpu"
    ))]
    pub fn with_test_driver(mut self, driver: impl FnOnce(crate::Robot) + Send + 'static) -> Self {
        self.settings.test_driver = Some(Box::new(driver));
        self.settings.developer_tools.robot_attached();
        #[cfg(feature = "renderer-wgpu")]
        if !self.settings.frame_pacing_explicit {
            self.settings.frame_pacing_mode = FramePacingMode::NoVsync;
        }
        self
    }

    #[cfg(all(
        feature = "desktop-shell",
        feature = "robot",
        feature = "renderer-wgpu"
    ))]
    #[doc(hidden)]
    pub fn with_robot_app_hook(
        mut self,
        hook: impl FnMut(String, String) -> Result<Option<String>, String> + 'static,
    ) -> Self {
        self.settings.robot_app_hook = Some(Box::new(hook));
        self
    }

    /// Run the application (Desktop platform).
    ///
    /// This method blocks the current thread and starts the platform event loop.
    /// It should be the last call in your `main` function.
    ///
    /// With the `embed` feature enabled, an IDE can set the endpoint environment
    /// variables `CRANPOSE_EMBED_ADDRESS` and `CRANPOSE_EMBED_TOKEN` to run this same
    /// application inside its preview panel. Without an endpoint it opens a
    /// desktop window as usual. Embedded failures are returned as
    /// `LaunchError::Embedded`.
    ///
    /// # Arguments
    ///
    /// * `content` - The root composable function of your application.
    #[cfg(all(
        feature = "desktop-shell",
        feature = "renderer-wgpu",
        not(target_os = "android")
    ))]
    pub fn try_run(self, content: impl FnMut() + 'static) -> Result<(), LaunchError> {
        #[cfg(feature = "embed")]
        if let Some(endpoint) = crate::embed::EmbedEndpoint::from_env() {
            return self.try_run_embedded(endpoint, content).map_err(Into::into);
        }
        crate::desktop::try_run(self.into_settings(), content)
    }

    /// Run the application (Desktop platform).
    ///
    /// Use [`AppLauncher::try_run`] when the caller needs a typed launch failure.
    #[cfg(all(
        feature = "desktop-shell",
        feature = "renderer-wgpu",
        not(target_os = "android")
    ))]
    pub fn run(self, content: impl FnMut() + 'static) -> ! {
        self.try_run(content)
            .unwrap_or_else(|error| exit_after_launch_error("desktop launch failed", &error));
        std::process::exit(0)
    }

    /// Run the application inside the host program that started it.
    ///
    /// Connects to `endpoint`, then draws every frame off screen and streams
    /// it to the host, which sends size, input and theme events back. The call
    /// returns when the host closes the connection. See [`crate::embed`].
    #[cfg(feature = "embed")]
    pub fn try_run_embedded(
        self,
        endpoint: crate::embed::EmbedEndpoint,
        content: impl FnMut() + 'static,
    ) -> Result<(), crate::embed::EmbedError> {
        crate::embed::try_run(self.into_settings(), endpoint, content)
    }

    /// Run the application inside the host program that started it, and exit
    /// the process when the host closes it.
    ///
    /// Use [`AppLauncher::try_run_embedded`] when the caller needs a typed
    /// failure.
    #[cfg(feature = "embed")]
    #[expect(clippy::print_stderr, reason = "a failed launch is reported")]
    pub fn run_embedded(
        self,
        endpoint: crate::embed::EmbedEndpoint,
        content: impl FnMut() + 'static,
    ) -> ! {
        match self.try_run_embedded(endpoint, content) {
            Ok(()) => std::process::exit(0),
            Err(error) => {
                eprintln!("embedded launch failed: {error}");
                std::process::exit(1)
            }
        }
    }

    /// Run the application (iOS platform).
    ///
    /// Drives winit's UIKit event loop and blocks for the lifetime of the app.
    /// `UIApplicationMain` is started by winit, so the iOS app binary needs no
    /// Objective-C entry point.
    ///
    /// # Arguments
    ///
    /// * `content` - The root composable function of your application.
    #[cfg(all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"))]
    pub fn try_run(self, content: impl FnMut() + 'static) -> Result<(), LaunchError> {
        crate::ios::try_run(self.into_settings(), content)
    }

    /// Run the application (iOS platform).
    ///
    /// Use [`AppLauncher::try_run`] when the caller needs a typed launch failure.
    #[cfg(all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"))]
    pub fn run(self, content: impl FnMut() + 'static) -> ! {
        self.try_run(content)
            .unwrap_or_else(|error| exit_after_launch_error("iOS launch failed", &error));
        std::process::exit(0)
    }

    /// iOS only: runs the board named by [`with_input_method`](Self::with_input_method)
    /// as the system keyboard. A keyboard extension's main function calls it.
    #[cfg(all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"))]
    pub fn run_keyboard_extension(self) -> ! {
        crate::ios::input_method::run(self.into_settings())
    }

    /// Run the application (Android platform).
    ///
    /// # Arguments
    ///
    /// * `app` - The `AndroidApp` handle provided by `android_activity`.
    /// * `content` - The root composable function of your application.
    #[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
    pub fn run(self, app: android_activity::AndroidApp, content: impl FnMut() + 'static) {
        crate::android::run(app, self.into_settings(), content);
    }

    /// Starts the process for an activity that draws Cranpose itself, with no
    /// window of Cranpose's: the logger, the services and the app's process
    /// start, as [`run`](Self::run) does before its first frame. Returns the
    /// settings for the activity's [`GuestView`](crate::GuestView).
    #[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
    pub fn start_android_host(self, app: &android_activity::AndroidApp) -> AppSettings {
        let settings = self.into_settings();
        crate::android::process::start_for_activity(app, &settings);
        crate::android::services::register(app.clone(), &settings.capabilities);
        crate::android::app_info::install_app_info(app);
        settings
    }

    /// Starts the process for a service the system started it for, with no
    /// activity. The export [`android_main!`](crate::android_main) writes
    /// calls it.
    #[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
    #[doc(hidden)]
    pub fn start_service_process(
        self,
        env: jni::EnvUnowned<'_>,
        class: jni::objects::JClass<'_>,
        context: jni::objects::JObject<'_>,
        share: jni::sys::jboolean,
    ) {
        let settings = self.into_settings();
        crate::android::process::start_for_service(env, class, context, share, settings);
    }

    /// Run the application (Web platform).
    ///
    /// Launches the app asynchronously targeting the canvas with the given ID.
    ///
    /// # Arguments
    ///
    /// * `canvas_id` - The DOM ID of the HTML `<canvas>` element to render into.
    /// * `content` - The root composable function.
    ///
    /// # Returns
    ///
    /// A `Promise` that resolves when the app is initialized (or fails).
    #[cfg(cranpose_web_runtime)]
    pub async fn run_web(
        self,
        canvas_id: &str,
        content: impl FnMut() + 'static,
    ) -> Result<(), wasm_bindgen::JsValue> {
        // An exported `async fn` of the app spawns this future, and `js_sys`
        // compiles what it spawns twice. The box keeps the start itself single.
        let start: std::pin::Pin<Box<dyn Future<Output = Result<(), wasm_bindgen::JsValue>>>> =
            Box::pin(crate::web::run(canvas_id, self.into_settings(), content));
        start.await
    }
}

impl Default for AppLauncher {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "tests/app_launcher_tests.rs"]
mod tests;
