#![deny(missing_docs)]
#![doc = include_str!("../README.md")]

extern crate self as cranpose;

#[cfg(feature = "image-loading")]
mod async_image;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(all(
    feature = "video",
    any(
        all(feature = "android", target_os = "android"),
        target_os = "linux",
        target_os = "windows"
    )
))]
mod player_audio;
#[cfg(all(
    feature = "video",
    any(
        target_os = "macos",
        target_os = "ios",
        all(feature = "android", target_os = "android"),
        target_os = "linux",
        target_os = "windows",
        all(
            feature = "web-shell",
            feature = "renderer-wgpu",
            target_arch = "wasm32",
            target_os = "unknown"
        )
    )
))]
mod player_control;
#[cfg(all(
    feature = "video",
    any(all(feature = "android", target_os = "android"), target_os = "linux")
))]
mod player_demux_engine;
#[cfg(all(
    feature = "video",
    any(
        all(feature = "android", target_os = "android"),
        target_os = "linux",
        target_os = "windows"
    )
))]
mod player_stream;
#[cfg(feature = "video")]
mod player_surface;
#[cfg(feature = "video")]
mod player_surface_intake;
#[cfg(feature = "video")]
mod player_ui;
#[cfg(all(
    feature = "video",
    any(
        all(feature = "android", target_os = "android"),
        target_os = "linux",
        target_os = "windows"
    )
))]
mod player_worker;
#[cfg(feature = "localization")]
mod system_languages;
#[cfg(all(
    feature = "video",
    feature = "renderer-wgpu",
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows",
        target_os = "linux"
    )
))]
mod video_convert;
#[cfg(any(test, cranpose_gpu_video))]
mod video_transform;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(feature = "localization")]
pub use system_languages::{
    ProvideApplicationLocalization, local_system_languages, system_languages,
};

#[cfg(any(test, all(feature = "android", target_os = "android")))]
pub mod android;
/// An in-process Cranpose component driven by its native host.
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
pub mod embedded_view;
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
pub use cranpose_app_shell::{TouchRouter, TouchSample};
#[cfg(feature = "renderer-wgpu")]
mod cover_pipeline;
#[cfg(feature = "renderer-wgpu")]
mod external_frames;
#[cfg(feature = "renderer-wgpu")]
pub use external_frames::{ExternalFrames, FrameTexture, FrameWriter, external_frame_gpu_bytes};
#[cfg(feature = "renderer-wgpu")]
mod gpu_context;
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
mod shared_gpu;
#[cfg(feature = "renderer-wgpu")]
pub use gpu_context::{GpuContext, GpuRequirements, gpu_context};
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
#[doc(hidden)]
pub use shared_gpu::ProcessGpuOwner;
#[cfg(all(
    feature = "renderer-wgpu",
    any(
        feature = "desktop-shell",
        all(feature = "android", target_os = "android"),
        all(feature = "ios", target_os = "ios"),
        all(feature = "web-shell", target_arch = "wasm32")
    )
))]
mod gpu_loss;
#[cfg(feature = "renderer-wgpu")]
mod guest_view;
#[cfg(any(
    test,
    all(feature = "desktop-shell", feature = "renderer-wgpu"),
    all(feature = "android", feature = "renderer-wgpu", target_os = "android")
))]
mod present_thread_setting;
pub use cranpose_render_common::RendererCapabilities;
#[cfg(feature = "renderer-wgpu")]
pub use cranpose_render_common::space::MeshVisit;
#[cfg(feature = "renderer-wgpu")]
pub use cranpose_render_wgpu::{
    GpuTarget, SCENE_DEPTH_FORMAT, after_first_present, frames_presented, texture_2d_descriptor,
};
#[cfg(feature = "renderer-wgpu")]
pub use guest_view::{GuestView, GuestViewError};
/// Custom `wgpu` backend dispatch traits for external GPU stacks.
#[cfg(feature = "wgpu-custom")]
pub use wgpu::custom as wgpu_custom;
#[cfg(any(
    test,
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios")
))]
mod cursor_move;
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
mod frame_readback;
pub mod input_method;
#[cfg(all(
    feature = "renderer-wgpu",
    any(
        all(feature = "android", target_os = "android"),
        all(feature = "ios", target_os = "ios")
    )
))]
mod keyboard_host;
/// Native views mounted in a Cranpose layout by an application-owned host.
pub mod native_view;
#[cfg(all(feature = "renderer-wgpu", not(target_arch = "wasm32")))]
mod offscreen_instance;
mod scoped_weak_stack;
#[cfg(any(
    test,
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios")
))]
mod uikit_editor_info;
#[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
pub use android::file_picker::open_content_uri;
#[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
pub use android::finish::finish_activity;
#[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
pub use android::host_text_input::AndroidInputMethod;
#[cfg(all(
    feature = "android",
    feature = "meta-entitlement",
    feature = "renderer-wgpu",
    target_os = "android"
))]
pub use android::meta_entitlement::{
    MetaEntitlement, begin_meta_entitlement, meta_entitlement, meta_entitlement_detail,
};
#[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
pub use android::permission_prompt::{
    AndroidPermission, android_permission, request_android_permissions,
};
#[cfg(any(
    test,
    all(feature = "desktop-shell", feature = "renderer-wgpu"),
    all(feature = "android", feature = "renderer-wgpu", target_os = "android"),
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
    cranpose_web_runtime
))]
mod accessibility;
#[cfg(any(
    test,
    all(feature = "android", feature = "renderer-wgpu", target_os = "android"),
    all(feature = "desktop-shell", feature = "renderer-wgpu"),
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
    cranpose_web_runtime
))]
mod accessibility_publish_policy;
mod android_entry;
#[cfg_attr(
    not(all(feature = "android", feature = "renderer-wgpu", target_os = "android")),
    expect(dead_code, reason = "only the Android backend hosts windows")
)]
#[cfg_attr(
    not(all(feature = "android", feature = "renderer-wgpu", target_os = "android")),
    expect(
        unreachable_pub,
        reason = "only an Android build with the wgpu renderer exports the host window"
    )
)]
mod android_host_window;
mod android_input;
#[cfg(all(feature = "renderer-wgpu", target_os = "android"))]
mod android_symbols;
mod app_launcher;
#[cfg(all(test, feature = "renderer-wgpu"))]
#[path = "tests/context_menu_reader.rs"]
mod context_menu_reader;
#[cfg(feature = "framebuffer")]
pub mod framebuffer;
#[cfg(feature = "preview")]
pub mod preview;
#[cfg(all(test, feature = "renderer-wgpu"))]
#[path = "tests/tagged_controls.rs"]
mod tagged_controls;
#[cfg(feature = "watchos")]
pub mod watchos;
#[cfg(feature = "preview")]
pub use cranpose_macros::preview;
#[cfg(feature = "embed")]
pub mod inspection;
#[cfg(feature = "renderer-wgpu")]
pub use cranpose_app_shell::inspector::{
    InspectorAction, InspectorControl, InspectorMode, InspectorNode, InspectorState,
};
mod host_environment;
#[cfg(all(feature = "ios", target_os = "ios"))]
pub mod ios;
mod native_window;
mod thread_state;
#[cfg(all(feature = "native-windows", not(target_arch = "wasm32")))]
pub mod window_host;
mod window_local;
#[cfg(all(feature = "native-windows", not(target_arch = "wasm32")))]
mod window_node;
#[cfg(any(
    all(feature = "desktop-shell", feature = "renderer-wgpu"),
    feature = "embed"
))]
mod window_shell;
/// Android activity state passed to the [`android_main!`] entry point.
#[cfg(all(feature = "android", target_os = "android"))]
pub use android_activity::AndroidApp;
#[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
pub use android_host_window::{
    AndroidHostWindowPositionError, AndroidHostWindowSizeError, AndroidHostWindowSizeStatus,
    AndroidHostWindowState, rememberAndroidHostWindowState,
};
#[cfg(all(
    feature = "renderer-wgpu",
    any(feature = "desktop-shell", all(feature = "ios", target_os = "ios"))
))]
pub use app_launcher::LaunchError;
pub use app_launcher::{
    AndroidGpuBackend, AndroidOverlayWindowOptions, AppFonts, AppLauncher, AppSettings,
    ApplicationPresence, CustomCursorSize, DefaultFont, LauncherFonts,
};
#[cfg(feature = "localized-arabic")]
pub use cranpose_fonts::ARABIC as ARABIC_FONT_PACK;
#[cfg(feature = "localized-cjk")]
pub use cranpose_fonts::CJK as CJK_FONT_PACK;
#[cfg(feature = "localized-devanagari")]
pub use cranpose_fonts::DEVANAGARI as DEVANAGARI_FONT_PACK;
#[cfg(any(
    feature = "localized-arabic",
    feature = "localized-devanagari",
    feature = "localized-cjk"
))]
pub use cranpose_fonts::FontPack;
pub use cranpose_render_common::font_source::{
    ANDROID_SYSTEM_FONT_DIR, DEFAULT_SYSTEM_FAMILY_WEIGHTS, FontLoadError, FontRegistry,
};
#[cfg(feature = "installed-fonts")]
pub use cranpose_render_common::installed_fonts::{install_font_bytes, install_font_file};
/// Shared font data accepted by [`AppLauncher::with_font_face_bytes`].
pub use cranpose_text::FontBytes;
pub use host_environment::{host_density, system_font_directory};
/// The JNI types the [`android_main!`] exports name.
#[cfg(all(feature = "android", target_os = "android"))]
#[doc(hidden)]
pub use jni as __android_jni;
pub use native_window::{
    WindowConfig, WindowFocus, WindowLevel, WindowModifierExt, WindowResizeDirection, WindowState,
    rememberWindowState, rememberWindowStateAt,
};
pub use window_local::LocalWindowState;
/// Includes the app capability declaration from the build script.
///
/// Defines `pub const CAPABILITIES: cranpose::capabilities::Capabilities` from
/// the file produced by `cranpose::capabilities::Declaration::emit`:
///
/// ```ignore
/// cranpose::app_capabilities!();
///
/// cranpose::android_main! {
///     launcher: cranpose::AppLauncher::new().with_capabilities(&CAPABILITIES),
///     content: my_app::Root,
/// }
/// ```
#[macro_export]
macro_rules! app_capabilities {
    () => {
        #[doc(hidden)]
        mod cranpose_declared_capabilities {
            use $crate::capabilities as cranpose_capabilities;

            include!(concat!(env!("OUT_DIR"), "/cranpose_capabilities.rs"));
        }
        pub use cranpose_declared_capabilities::CAPABILITIES;
    };
}

macro_rules! renderer_wgpu_platform_modules {
    ($($name:ident),+ $(,)?) => {
        $(
            #[cfg(all(
                feature = "renderer-wgpu",
                any(
                    feature = "desktop-shell",
                    all(feature = "android", target_os = "android"),
                    all(feature = "ios", target_os = "ios"),
                    all(feature = "web-shell", target_arch = "wasm32")
                )
            ))]
            mod $name;
        )+
    };
}

renderer_wgpu_platform_modules!(present_mode, surface_format, wgpu_surface);

#[cfg(feature = "audio")]
pub use cranpose_audio::{AudioEngine, install as install_audio};
/// Declare app services, permissions and required hardware in the build script.
/// [`app_capabilities!`](crate::app_capabilities) includes the generated values.
pub use cranpose_capabilities as capabilities;
mod composition_api {
    pub use cranpose_core::{
        BlockingError, BlockingExecutor, BlockingExecutorConfig, BlockingTask, BlockingWork,
        CollectEvents, CompositionLocal, CompositionLocalProvider, ComputedState, CoroutineScope,
        DisposableEffect, DisposableEffectResult, DisposableEffectScope, EventStream,
        LaunchedEffect, LaunchedEffectScope, MovableContent, MutableState, SnapshotStateList,
        SnapshotStateMap, State, StaticCompositionLocal, TaskHandle, WorkerCall, WorkerData,
        WorkerJob, collectAsState, compositionLocalOf, computedStateOf, delay, derivedStateOf,
        forget_movable, interval, key, launchBlocking, movable, movableContentOf, mutableStateList,
        mutableStateListOf, mutableStateMap, mutableStateMapOf, mutableStateOf,
        mutableStateOfNeverEqual, produceState, remember, rememberCoroutineScope,
        rememberEventStream, rememberKeyed, rememberMovableContentOf, rememberMutableStateOf,
        rememberMutableStateOfNeverEqual, rememberUpdatedState, runAfter, staticCompositionLocalOf,
        withBlocking,
    };
}
#[cfg(feature = "image-loading")]
pub use async_image::AsyncImage;
pub use composition_api::*;
/// Glass controls, themes and motion for Cranpose apps.
/// Import common components with `use cranpose::liquid::prelude::*;`.
pub use cranpose_liquid as liquid;
#[cfg(feature = "media-backend")]
pub use cranpose_media::{SoftwareMediaPlayer, path_from_uri, uri_for_path};
/// Whether the host's current application theme is dark.
pub use cranpose_services::isSystemInDarkTheme;
pub use cranpose_services::*;
pub use cranpose_ui::*;
#[cfg(feature = "video")]
pub use player_surface::{PlayerSurface, VideoSurfaceSource, rememberPlayerDecodedFrames};
#[cfg(feature = "video")]
pub use player_surface_intake::{
    FramePresenter, PlayerSurfaceIntake, PresentError, video_surface_supported,
};
#[cfg(feature = "video")]
pub use player_ui::*;

/// Installs the native zero-copy [`Player`] backend for the current
/// platform.
///
/// Desktop, iOS, Android, and Web launchers call this automatically on startup when the `video`
/// feature is enabled; embedded views and standalone tests may call it directly.
#[cfg(feature = "video")]
pub fn install_player() {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    apple::player::register();
    #[cfg(all(feature = "android", target_os = "android"))]
    android::player::register();
    #[cfg(target_os = "linux")]
    linux::player::register();
    #[cfg(target_os = "windows")]
    windows::player::register();
    #[cfg(all(
        feature = "web-shell",
        feature = "renderer-wgpu",
        target_arch = "wasm32",
        target_os = "unknown"
    ))]
    web::player::register();
}

static KEEP_SCREEN_ON_EFFECTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Keeps the platform display awake while this call remains in composition and
/// `enabled` is true. Multiple active callers are reference-counted.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn KeepScreenOn(enabled: bool) {
    cranpose_core::__disposable_effect_impl(
        caller_location_key().scoped(cranpose_core::location_key!()),
        enabled,
        move |scope| {
            if !enabled {
                return DisposableEffectResult::default();
            }
            if KEEP_SCREEN_ON_EFFECTS.fetch_add(1, std::sync::atomic::Ordering::AcqRel) == 0 {
                set_keep_screen_on(true);
            }
            scope.on_dispose(move || {
                if KEEP_SCREEN_ON_EFFECTS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 1 {
                    set_keep_screen_on(false);
                }
            })
        },
    );
}

/// Installs a declared bundled-asset set on a worker and returns the outcome
/// on the UI runtime. Work is cancelled with the owning composition.
#[cfg(not(target_arch = "wasm32"))]
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn BundledAssetInstallEffect<K: PartialEq + 'static>(
    keys: K,
    spec: BundledAssetInstallSpec,
    on_result: impl FnOnce(Result<BundledAssetInstallOutcome, BundledAssetError>) + 'static,
) {
    cranpose_core::__launched_effect_impl(
        caller_location_key().scoped(cranpose_core::location_key!()),
        std::panic::Location::caller().into(),
        keys,
        async move |scope| {
            scope.launch_background(
                move |_token| async move { install_bundled_asset_set(&spec) },
                on_result,
            );
        },
    );
}

/// Registers a lifecycle observer for the lifetime of the current composition.
///
/// Screens that only need the current state read
/// [`cranpose_services::local_lifecycle_state`] instead; this is for work that
/// must react to a *transition*.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn LifecycleEffect<K: PartialEq + 'static>(
    keys: K,
    observer: impl FnMut(LifecycleEvent) + 'static,
) {
    let transitions = rememberLifecycleEvents();
    CollectEvents(transitions, keys, observer);
}

/// Remembers observable application update state for the current composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberAppUpdateState() -> State<AppUpdateStatus> {
    let updates = rememberEventStream((), |sender| {
        observe_app_update_status(move |status| sender.send(status))
    });
    collectAsState(updates, (), app_update_status())
}

/// Runs `on_frame` on every animation frame while `running` is true.
///
/// This is the framework-owned animation loop for games and other custom-drawn
/// content. `running` is ordinary observable state the caller derives — a
/// simulation flag, "the window is visible", "a gesture is in progress" — and
/// the loop starts and stops with it. There is no wake handle to hold and no
/// scheduler to poke: stopping is a state change like any other.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn FrameEffect<K: PartialEq + 'static>(
    keys: K,
    running: bool,
    on_frame: impl FnMut(u64) + 'static,
) {
    let on_frame: std::rc::Rc<std::cell::RefCell<dyn FnMut(u64)>> =
        std::rc::Rc::new(std::cell::RefCell::new(on_frame));
    let on_frame = rememberUpdatedState(on_frame);
    cranpose_core::__launched_effect_impl(
        caller_location_key().scoped(cranpose_core::location_key!()),
        std::panic::Location::caller().into(),
        (keys, running),
        async move |scope| {
            if !running {
                return;
            }
            let clock = scope.runtime().frame_clock();
            loop {
                let now = clock.next_frame().await;
                (on_frame.value().borrow_mut())(now);
            }
        },
    );
}

#[doc(hidden)]
pub use cranpose_core::{
    __branch_group_scope_advance, __branch_group_scope_deferred, __current_composer,
    __inline_source_scope, __source_scope, __worker, CallbackHolder, ComposableGroup, Composer,
    Key, ParamReturnState, ParamState, RecomposeScope, ReturnSlot, ValueSlotHandle,
    branch_location_key, cached_composable_definition_key, caller_location_key,
    composable_definition_key, composable_identity_key, const_location_key, constant_value_key,
    debug_label_current_scope, hot_branch_key, hot_definition_key, hot_origin, location_key,
    noted_location_key, refresh_param, refresh_shared_param, store_param, with_current_composer,
};

#[cfg(all(
    feature = "desktop-shell",
    feature = "robot",
    feature = "renderer-wgpu"
))]
#[doc(hidden)]
pub type RobotAppHook = dyn FnMut(String, String) -> Result<Option<String>, String>;

/// App setup, state, layout and platform guides.
#[cfg(doc)]
pub mod _docs;

/// Convenience imports for Cranpose applications.
pub mod prelude {
    pub use cranpose_services::*;
    pub use cranpose_ui::*;

    #[cfg(feature = "image-loading")]
    pub use crate::async_image::AsyncImage;
    #[cfg(feature = "video")]
    pub use crate::player_surface::{PlayerSurface, VideoSurfaceSource};
    #[cfg(feature = "video")]
    pub use crate::player_surface_intake::video_surface_supported;
    #[cfg(feature = "video")]
    pub use crate::player_ui::*;
    #[cfg(all(feature = "android", feature = "renderer-wgpu", target_os = "android"))]
    pub use crate::{
        AndroidHostWindowPositionError, AndroidHostWindowSizeError, AndroidHostWindowSizeStatus,
        AndroidHostWindowState, rememberAndroidHostWindowState,
    };
    pub use crate::{
        AndroidOverlayWindowOptions, AppFonts, AppLauncher, AppSettings, WebView, WebViewEvent,
        WindowConfig, WindowLevel, WindowModifierExt, WindowResizeDirection, WindowState,
        composition_api::*, rememberWindowState, rememberWindowStateAt,
    };
    #[cfg(all(
        feature = "desktop-menus",
        feature = "renderer-wgpu",
        any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_arch = "wasm32"))
        )
    ))]
    pub use crate::{CheckItem, KeyShortcut, Menu, MenuBar, MenuEntry, MenuItem, Tray, TraySpec};
}

#[cfg(any(
    all(feature = "desktop-shell", feature = "renderer-wgpu"),
    all(feature = "android", feature = "renderer-wgpu", target_os = "android"),
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"),
    cranpose_web_runtime,
    feature = "embed",
    feature = "framebuffer"
))]
pub(crate) mod platform_env;

#[cfg(any(
    all(feature = "desktop-shell", feature = "renderer-wgpu"),
    all(feature = "android", feature = "renderer-wgpu", target_os = "android"),
    all(feature = "ios", target_os = "ios"),
    feature = "embed"
))]
mod pipeline_cache_file;

/// Names the Apple App Group shared between an iOS host application and its
/// app extensions (such as a keyboard extension).
///
/// Call this before launching the host or keyboard so Cranpose stores its
/// Metal binary archive and kept shader pixel cache inside the shared group
/// container instead of each process's isolated sandbox. On non-iOS targets
/// this is a no-op.
pub fn set_ios_app_group(group_id: &str) {
    #[cfg(all(feature = "ios", target_os = "ios"))]
    pipeline_cache_file::set_ios_app_group(group_id);
    #[cfg(not(all(feature = "ios", target_os = "ios")))]
    let _: &str = group_id;
}

/// Registers a single build-time precompiled runtime shader variant keyed by
/// `(source_hash, overrides_hash)`.
///
/// Registered variants take priority over Cranpose's built-in framework
/// bytecode, allowing apps that compile framework shaders (such as Liquid
/// Glass) into an offline `metal-tt` binary archive — or WebGPU pre-folded WGSL
/// bundles — to use them automatically.
pub fn register_precompiled_shader_variant(
    source_hash: u64,
    overrides_hash: u64,
    precompiled: PrecompiledShader,
) {
    #[cfg(feature = "renderer-wgpu")]
    cranpose_render_wgpu::precompiled_shaders::register_precompiled_shader_variant(
        source_hash,
        overrides_hash,
        precompiled,
    );
    #[cfg(not(feature = "renderer-wgpu"))]
    let _ = (source_hash, overrides_hash, precompiled);
}

/// Registers a batch of precompiled runtime shader variants produced by
/// `cranpose-shader-precompile`'s generated `precompiled_variants()` helper.
pub fn register_precompiled_shader_variants(
    variants: impl IntoIterator<Item = (u64, u64, PrecompiledShader)>,
) {
    #[cfg(feature = "renderer-wgpu")]
    cranpose_render_wgpu::precompiled_shaders::register_precompiled_shader_variants(variants);
    #[cfg(not(feature = "renderer-wgpu"))]
    let _ = variants;
}

/// Registers an offline-compiled Apple Metal binary archive file at `path`
/// (for example produced by `cranpose-shader-precompile` via `metal-tt`) so
/// Metal devices memory-map it alongside the writable disk cache.
///
/// Call this before launching the application or keyboard extension. When
/// `target_archs` is non-empty, the archive is loaded only on GPUs whose
/// architecture name (such as `"applegpu_g18p"`) is listed. On non-Apple
/// targets this is a no-op.
pub fn register_prebuilt_metal_archive(path: impl Into<std::path::PathBuf>, target_archs: &[&str]) {
    #[cfg(all(feature = "renderer-wgpu", any(target_os = "macos", target_os = "ios")))]
    cranpose_render_wgpu::pipeline_disk_cache::register_prebuilt_metal_archive(
        path.into(),
        target_archs,
    );
    #[cfg(not(all(feature = "renderer-wgpu", any(target_os = "macos", target_os = "ios"))))]
    let _ = (path, target_archs);
}

/// Locates a bundled offline-compiled Metal binary archive by `filename` inside
/// the application or extension bundle (checking beside the executable, in
/// `../Resources/`, in the containing `.app` bundle `../../` for iOS app
/// extensions, and inside `PlugIns/*.appex/` for iOS host apps) and registers
/// it for `target_archs`.
///
/// Intended to be called directly with the `BINARY_ARCHIVE_FILE` and
/// `BINARY_ARCHIVE_ARCHS` constants generated by `cranpose-shader-precompile`.
/// On non-Apple targets or when `filename` is `None`, this is a no-op.
pub fn register_bundle_metal_archive(filename: Option<&str>, target_archs: &[&str]) {
    #[cfg(all(feature = "renderer-wgpu", any(target_os = "macos", target_os = "ios")))]
    if let Some(name) = filename
        && !name.is_empty()
        && let Some(found) = find_bundle_metal_archive(name)
    {
        cranpose_render_wgpu::pipeline_disk_cache::register_prebuilt_metal_archive(
            found,
            target_archs,
        );
    }
    #[cfg(not(all(feature = "renderer-wgpu", any(target_os = "macos", target_os = "ios"))))]
    let _ = (filename, target_archs);
}

#[cfg(all(feature = "renderer-wgpu", any(target_os = "macos", target_os = "ios")))]
fn find_bundle_metal_archive(name: &str) -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let direct = [
        dir.join(name),
        dir.join("..").join("Resources").join(name),
        dir.join("..").join("..").join(name),
    ];
    if let Some(found) = direct.into_iter().find(|path| path.is_file()) {
        return Some(found);
    }
    let plugins = std::fs::read_dir(dir.join("PlugIns")).ok()?;
    plugins
        .filter_map(Result::ok)
        .map(|entry| entry.path().join(name))
        .find(|path| path.is_file())
}

#[cfg(any(
    all(feature = "desktop-shell", feature = "renderer-wgpu"),
    feature = "embed"
))]
mod application_id;

#[cfg(feature = "embed")]
pub mod embed;
#[cfg(feature = "embed")]
mod embed_frame;
#[cfg(feature = "embed")]
mod embed_input;
#[cfg(feature = "embed")]
mod embed_overlay;
#[cfg(feature = "embed")]
mod embed_protocol;
#[cfg(feature = "embed")]
mod embed_surfaces;

#[cfg(any(
    test,
    all(feature = "android", feature = "renderer-wgpu", target_os = "android")
))]
mod frame_lead;
#[cfg(any(
    test,
    all(feature = "android", feature = "renderer-wgpu", target_os = "android")
))]
mod frame_pacer;
#[cfg(feature = "renderer-wgpu")]
#[cfg_attr(
    not(any(
        all(feature = "android", target_os = "android"),
        all(feature = "ios", target_os = "ios")
    )),
    allow(
        dead_code,
        reason = "only the Android and iOS backends set memory hints"
    )
)]
pub(crate) mod gpu_limits;
#[cfg(any(
    test,
    all(feature = "android", feature = "renderer-wgpu", target_os = "android")
))]
mod vsync_period;

#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
mod cursor_scale;
#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
pub mod desktop;
#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
pub use desktop::integration::{
    DesktopIntegration, DesktopIntegrationContext, DesktopWaker, DesktopWindow, DesktopWindowId,
};
#[cfg(all(
    feature = "global-shortcuts",
    feature = "renderer-wgpu",
    any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_arch = "wasm32"))
    )
))]
pub use desktop::menus::GlobalShortcut;
#[cfg(all(
    feature = "global-shortcuts",
    feature = "robot",
    feature = "renderer-wgpu",
    any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_arch = "wasm32"))
    )
))]
#[doc(hidden)]
pub use desktop::menus::robot_press_global_shortcut;
#[cfg(all(
    feature = "desktop-menus",
    feature = "renderer-wgpu",
    any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_arch = "wasm32"))
    )
))]
pub use desktop::menus::{
    CheckItem, KeyShortcut, Menu, MenuBar, MenuEntry, MenuItem, Tray, TraySpec, WindowMenuBar,
};
#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
pub use desktop::set_application_presence;
/// The raw window handle traits a [`DesktopWindow`] implements, at the
/// version the shell uses.
#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
pub use raw_window_handle;
#[cfg(any(
    all(feature = "desktop-shell", feature = "renderer-wgpu"),
    cranpose_web_runtime
))]
mod host_surface_resize;

macro_rules! define_process_info {
    ($($pred:tt)+) => {
        #[cfg($($pred)+)]
        mod process_info;

        #[cfg(feature = "renderer-wgpu")]
        pub(crate) fn host_process_memory_limit_bytes() -> Option<u64> {
            #[cfg($($pred)+)]
            {
                process_info::process_memory_limit_bytes()
            }
            #[cfg(not($($pred)+))]
            {
                None
            }
        }
    };
}

define_process_info!(any(
    all(feature = "watchos", target_os = "watchos"),
    all(
        feature = "renderer-wgpu",
        any(
            all(
                unix,
                any(
                    feature = "desktop-shell",
                    feature = "embed",
                    all(feature = "android", target_os = "android"),
                    all(feature = "ios", target_os = "ios")
                )
            ),
            all(
                target_os = "windows",
                any(feature = "desktop-shell", feature = "embed")
            )
        )
    )
));

#[cfg(feature = "renderer-wgpu")]
mod gpu_memory_budget;

#[cfg(any(
    all(feature = "desktop-shell", feature = "renderer-wgpu"),
    all(feature = "ios", feature = "renderer-wgpu", target_os = "ios")
))]
mod winit_pointer;

#[cfg(all(feature = "ios", feature = "renderer-wgpu", target_os = "ios"))]
mod winit_touch;

#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
mod winit_wheel;

#[cfg(all(
    feature = "robot",
    feature = "desktop-shell",
    feature = "renderer-wgpu"
))]
mod robot;

#[cfg(target_vendor = "apple")]
mod apple;

#[cfg(all(feature = "watchos", target_os = "watchos"))]
mod watchos_services;

#[cfg(all(feature = "watchos", feature = "heart-rate", target_os = "watchos"))]
mod watchos_heart_rate;

#[cfg(all(
    feature = "desktop-shell",
    feature = "renderer-wgpu",
    target_os = "linux"
))]
mod linux_network;

#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
#[expect(
    clippy::print_stderr,
    reason = "the recorder reports to the developer who started it"
)]
pub mod recorder;

#[cfg(any(test, cranpose_web_runtime))]
pub mod web;

/// Development frame pacing and FPS statistics types.
#[cfg(all(feature = "desktop-shell", feature = "renderer-wgpu"))]
pub use cranpose_app_shell::{DevOptions, FpsStats, FramePacingMode};
#[cfg(all(
    feature = "desktop-shell",
    feature = "robot",
    feature = "renderer-wgpu"
))]
pub use cranpose_render_wgpu::{pipelines_created, pipelines_created_off_frame};
#[cfg(all(
    feature = "desktop-shell",
    feature = "robot",
    feature = "renderer-wgpu"
))]
pub use robot::{
    Robot, RobotPresentationInfo, RobotScreenshot, RobotTimelineAction, RobotTimelineStep,
    SemanticElement, SemanticRect,
};

#[cfg(all(test, feature = "desktop-shell", feature = "renderer-wgpu"))]
pub(crate) fn test_scratch_dir(tag: &str) -> std::path::PathBuf {
    cranpose_core::test_scratch_dir(env!("CARGO_MANIFEST_DIR"), tag)
}
mod webview;
pub use webview::{WebView, WebViewEvent};

#[cfg(any(
    all(
        feature = "webview",
        feature = "renderer-wgpu",
        any(
            all(feature = "android", target_os = "android"),
            all(feature = "ios", target_os = "ios"),
            all(
                feature = "desktop-shell",
                any(target_os = "macos", target_os = "windows", target_os = "linux")
            )
        )
    ),
    all(feature = "webview", cranpose_web_runtime)
))]
mod webview_host;
#[cfg(all(
    feature = "webview",
    feature = "renderer-wgpu",
    any(
        all(feature = "ios", target_os = "ios"),
        all(
            feature = "desktop-shell",
            any(target_os = "macos", target_os = "windows", target_os = "linux")
        )
    )
))]
mod wry_webview;
