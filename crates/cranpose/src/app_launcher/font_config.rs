use std::path::Path;

use cranpose_render_common::font_source::{
    DEFAULT_SYSTEM_FAMILY_WEIGHTS, FontLoadError, FontRegistry,
};
use cranpose_text::FontBytes;
use cranpose_ui::text::{FontFamily, FontStyle, FontWeight};

use super::{AppFonts, AppLauncher, LauncherFonts};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "font configuration builders live in their own submodule"
)]
impl<Fonts: LauncherFonts> AppLauncher<Fonts> {
    /// Set fonts to use for text rendering, in place of the embedded face. An
    /// app that passes no font here and names none elsewhere draws no text:
    /// leave the call out for the embedded face.
    ///
    /// # Arguments
    ///
    /// * `fonts` - A slice of static byte slices, each representing a font file (e.g., `.ttf` or `.otf`).
    ///
    /// # Example
    ///
    /// ```no_run
    /// # macro_rules! include_bytes { ($path:literal) => { &[] } }
    /// use cranpose::AppLauncher;
    ///
    /// static FONTS: &[&[u8]] = &[include_bytes!("../assets/MyFont.ttf")];
    ///
    /// AppLauncher::new().with_fonts(FONTS);
    /// ```
    pub fn with_fonts(self, fonts: &'static [&'static [u8]]) -> AppLauncher<AppFonts> {
        let mut launcher = self.supplying_fonts();
        launcher.settings.fonts = Some(fonts);
        launcher
    }

    /// Register a font family from files on disk.
    ///
    /// Each [`FontFile`](cranpose_ui::text::FontFile) declares the weight and
    /// style its file provides, and a `TextStyle` naming the same family picks
    /// between them. The files are read and parsed here, once, before the app
    /// runs — nothing re-reads them per frame or per string.
    ///
    /// A family whose files cannot be read is reported and skipped; text asking
    /// for it draws in another of the app's faces. The embedded face is not
    /// there to catch it, so an app whose fonts all fail to load draws no text.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use cranpose::{
    ///     AppLauncher,
    ///     text::{FontFamily, FontFile, FontWeight},
    /// };
    ///
    /// let roboto = FontFamily::file_backed(vec![
    ///     FontFile::new("/system/fonts/Roboto-Regular.ttf"),
    ///     FontFile::new("/system/fonts/Roboto-Regular.ttf").with_weight(FontWeight::MEDIUM),
    ///     FontFile::new("/system/fonts/Roboto-Regular.ttf").with_weight(FontWeight::BOLD),
    /// ])
    /// .expect("a family needs at least one file");
    ///
    /// let launcher = AppLauncher::new().with_font_family(&roboto);
    /// ```
    pub fn with_font_family(self, family: &FontFamily) -> AppLauncher<AppFonts> {
        let mut launcher = self.supplying_fonts();
        if let Err(error) = launcher.settings.font_registry.register_family(family) {
            log::warn!("font family could not be loaded: {error}");
        }
        launcher
    }

    /// Register a font family from bytes the app already holds.
    ///
    /// Use this for fonts that are not files on disk — an archive entry, a
    /// download cache, or an asset `cranpose-assets` resolved out of a desktop
    /// bundle (its `load_bytes` returns exactly what this wants). For an APK
    /// asset use `AppLauncher::with_android_asset_font` instead: APK entries
    /// are not filesystem paths, so a path resolver cannot reach them.
    ///
    /// ```no_run
    /// use cranpose::{
    ///     AppLauncher,
    ///     text::{FontFamily, FontStyle, FontWeight},
    /// };
    ///
    /// # fn load(bytes: Vec<u8>) {
    /// let launcher = AppLauncher::new().with_font_face_bytes(
    ///     &FontFamily::named("Roboto"),
    ///     FontWeight::NORMAL,
    ///     FontStyle::Normal,
    ///     bytes,
    /// );
    /// # }
    /// ```
    pub fn with_font_face_bytes(
        self,
        family: &FontFamily,
        weight: FontWeight,
        style: FontStyle,
        bytes: impl Into<FontBytes>,
    ) -> AppLauncher<AppFonts> {
        let mut launcher = self.supplying_fonts();
        if let Err(error) = launcher
            .settings
            .font_registry
            .register_face_bytes(family, weight, style, bytes)
        {
            log::warn!("font face could not be loaded: {error}");
        }
        launcher
    }

    /// Register one variable font family at the requested OpenType weights.
    ///
    /// The same process-lifetime bytes back every instance. Each requested
    /// weight is instantiated once during startup and then selected by text
    /// styles for the lifetime of the app. Each number is an OpenType `wght`
    /// coordinate; a weight the font cannot provide is skipped and reported.
    ///
    /// ```no_run
    /// use cranpose::{AppLauncher, text::FontFamily};
    ///
    /// # fn configure(font: &'static [u8]) {
    /// let _launcher = AppLauncher::new().with_variable_font_family_bytes(
    ///     &FontFamily::named("My Variable Font"),
    ///     font,
    ///     &[400, 500, 700],
    /// );
    /// # }
    /// ```
    pub fn with_variable_font_family_bytes(
        self,
        family: &FontFamily,
        bytes: &'static [u8],
        weights: &[u16],
    ) -> AppLauncher<AppFonts> {
        let mut launcher = self.supplying_fonts();
        let mut first_error = None;
        for &weight in weights {
            if let Err(error) = launcher.settings.font_registry.register_face_bytes(
                family,
                FontWeight(weight),
                FontStyle::Normal,
                FontBytes::from(bytes),
            ) {
                first_error.get_or_insert(error);
            }
        }
        if let Some(error) = first_error {
            log::warn!("variable font family could not be loaded: {error}");
        }
        launcher
    }

    /// Register a multilingual font pack enabled through a `localized-*`
    /// Cranpose feature.
    ///
    /// The pack supplies its family name, static bytes, and requested weights.
    /// ```no_run
    /// use cranpose::{ARABIC_FONT_PACK, AppLauncher};
    ///
    /// let launcher = AppLauncher::new().with_font_pack(&ARABIC_FONT_PACK);
    /// ```
    #[cfg(any(
        feature = "localized-arabic",
        feature = "localized-devanagari",
        feature = "localized-cjk"
    ))]
    pub fn with_font_pack(self, pack: &cranpose_fonts::FontPack) -> AppLauncher<AppFonts> {
        self.with_variable_font_family_bytes(
            &FontFamily::named(pack.family_name()),
            pack.bytes(),
            pack.weights(),
        )
    }

    /// Register a font face shipped in the APK's `assets/` directory.
    ///
    /// APK entries are not filesystem paths, so `with_font_family` cannot reach
    /// them; the asset manager the activity already owns can. Call this from
    /// `android_main`, where the `AndroidApp` exists:
    ///
    /// ```no_run
    /// # #[cfg(target_os = "android")]
    /// # fn main(app: android_activity::AndroidApp) {
    /// use cranpose::{
    ///     AppLauncher,
    ///     text::{FontFamily, FontStyle, FontWeight},
    /// };
    ///
    /// let launcher = AppLauncher::new().with_android_asset_font(
    ///     &app,
    ///     &FontFamily::named("Roboto"),
    ///     FontWeight::NORMAL,
    ///     FontStyle::Normal,
    ///     "fonts/Roboto-Regular.ttf",
    /// );
    /// # }
    /// ```
    #[cfg(all(feature = "android", target_os = "android"))]
    pub fn with_android_asset_font(
        self,
        app: &android_activity::AndroidApp,
        family: &FontFamily,
        weight: FontWeight,
        style: FontStyle,
        asset_path: &str,
    ) -> AppLauncher<AppFonts> {
        let mut launcher = self.supplying_fonts();
        let Ok(asset_name) = std::ffi::CString::new(asset_path) else {
            log::warn!("asset font path is not a valid C string: {asset_path}");
            return launcher;
        };
        let Some(mut asset) = app.asset_manager().open(&asset_name) else {
            log::warn!("no font asset at {asset_path}");
            return launcher;
        };
        if let Err(error) = launcher
            .settings
            .font_registry
            .register_face_reader(family, weight, style, &mut asset)
        {
            log::warn!("font asset {asset_path} could not be loaded: {error}");
        }
        launcher
    }

    /// Bind a generic family (`FontFamily::SansSerif`, `Serif`, `Monospace`,
    /// `Cursive`) to the platform's own typeface for it, at Regular, Medium and
    /// Bold.
    ///
    /// Styles keep naming the generic family and draw in the platform's
    /// typeface for it. On Android this is how an app matches what Jetpack
    /// Compose draws for `FontFamily.SansSerif`, because the platform backs
    /// that alias with its own Roboto.
    ///
    /// `directory` is the platform's font directory —
    /// [`ANDROID_SYSTEM_FONT_DIR`](cranpose_render_common::font_source::ANDROID_SYSTEM_FONT_DIR)
    /// on Android. If nothing there backs the family, the failure is reported
    /// and text draws in the app's other faces.
    pub fn with_system_font_family(
        self,
        directory: impl AsRef<Path>,
        family: &FontFamily,
    ) -> AppLauncher<AppFonts> {
        let mut launcher = self.supplying_fonts();
        if let Err(error) = launcher.settings.font_registry.register_system_family(
            directory,
            family,
            DEFAULT_SYSTEM_FAMILY_WEIGHTS,
        ) {
            log::warn!("system font family could not be loaded: {error}");
        }
        launcher
    }

    /// Registers a family from the fonts this platform ships, without the
    /// application naming a directory.
    ///
    /// Where a system keeps its fonts is the platform's business, and an
    /// application that spells the path out has target-specific code in it and
    /// draws in the wrong typeface on the target it did not spell out. Every
    /// weight in `weights` is resolved the way the platform resolves it, so a
    /// weight the system has no file for lands on the face it would have
    /// returned rather than being skipped.
    ///
    /// Platforms with no readable font directory — the browser, which has no
    /// filesystem and draws with the fonts the page already has — register
    /// nothing and leave the app on its own faces, so a web build needs faces
    /// of its own.
    pub fn with_system_fonts(
        self,
        family: &FontFamily,
        weights: &[FontWeight],
    ) -> AppLauncher<AppFonts> {
        let mut launcher = self.supplying_fonts();
        let Some(directory) = crate::system_font_directory() else {
            return launcher;
        };
        let weights = if weights.is_empty() {
            DEFAULT_SYSTEM_FAMILY_WEIGHTS
        } else {
            weights
        };
        if let Err(error) = launcher
            .settings
            .font_registry
            .register_system_family(directory, family, weights)
        {
            log::warn!("system font family could not be loaded: {error}");
        }
        launcher
    }

    /// Register fonts through the registry directly, for apps that want the
    /// per-face `Result` rather than a logged warning.
    pub fn with_fonts_from(
        self,
        register: impl FnOnce(&mut FontRegistry) -> Result<(), FontLoadError>,
    ) -> AppLauncher<AppFonts> {
        let mut launcher = self.supplying_fonts();
        if let Err(error) = register(&mut launcher.settings.font_registry) {
            log::warn!("app font registration failed: {error}");
        }
        launcher
    }

    /// Android only: register the platform's `sans-serif`, `serif` and
    /// `monospace` faces from
    /// [`ANDROID_SYSTEM_FONT_DIR`](cranpose_render_common::font_source::ANDROID_SYSTEM_FONT_DIR),
    /// so styles naming those generic families draw in the system typeface.
    /// Other targets register nothing here and need faces of their own.
    ///
    /// Android backs those aliases with variable fonts on modern builds; the
    /// registry instances them per weight on their `wght` axis rather than
    /// drawing every weight at the file's default.
    ///
    /// Text that names no family at all also lands on the system face, because
    /// registered faces outrank the plain `with_fonts()` bytes on a tie — the
    /// same thing Compose does, where `FontFamily.Default` is `sans-serif` on
    /// Android. An app that wants its own bundled font for unnamed text should
    /// leave this off and register its family by name instead.
    pub fn with_android_system_fonts(self) -> AppLauncher<AppFonts> {
        let mut launcher = self.supplying_fonts();
        launcher.settings.android_system_fonts = true;
        launcher
    }

    /// Draws the characters missing from the app's own typefaces, such as
    /// Arabic, Chinese or Tamil ones, with the fonts of the system.
    ///
    /// No font of the system is opened at startup. The first text with such a
    /// character asks the system for the font in which it draws the character
    /// in the language of the text: the font matcher of Android 10 and later,
    /// CoreText on Apple systems, and fontconfig on Linux. Windows and older
    /// Androids have a list of their fonts. A character that no font has stays
    /// a box, and so do Simplified Chinese ones on iOS 18 and later, whose only
    /// font for them has outlines in a format of Apple's own.
    ///
    /// The web and CranOS have no fonts to ask for, and nothing changes there.
    #[cfg(feature = "installed-fonts")]
    pub fn with_system_fallback_fonts(mut self) -> Self {
        self.settings.system_fallback_fonts = true;
        self
    }
}
