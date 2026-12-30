#![expect(unsafe_code, reason = "JNI and NDK calls into the Android system")]
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};

use cranpose_platform_android::SurfaceBorder;
use cranpose_services::{
    DayOfWeek, HostController, PlatformDirectories, ScreenPrivacyBackend, ScreenshotEvent,
    SystemBarIcons, publish_screenshot_event, set_application_id, set_host_controller,
    set_platform_screen_privacy,
};
use jni::{
    Env, EnvUnowned, jni_sig, jni_str,
    objects::{JObject, JString, JValue},
};

use super::{
    jni::{AndroidContext, clear_pending_android_jni_exception, with_android_activity_env},
    surface_border,
};

#[derive(Clone)]
struct AndroidHost {
    context: &'static AndroidContext,
    directories: Option<PlatformDirectories>,
    /// The activity once one runs; what needs a window waits for it.
    activity: Option<android_activity::AndroidApp>,
}

/// The host of a process before any activity runs.
static PROCESS_HOST: OnceLock<AndroidHost> = OnceLock::new();

impl AndroidHost {
    /// Calls the activity's `name()` method taking `args`, if an activity runs.
    fn call_activity(
        &self,
        name: &'static jni::strings::JNIStr,
        signature: jni::signature::MethodSignature<'static, 'static>,
        args: &[JValue<'_>],
    ) {
        let Some(app) = &self.activity else {
            return;
        };
        let _ = with_android_activity_env(app, |env, activity| {
            env.call_method(&activity, name, signature, args)
                .map(|_| ())
                .map_err(|e| {
                    clear_pending_android_jni_exception(env);
                    e.to_string()
                })
        });
    }
}

impl HostController for AndroidHost {
    fn set_keep_screen_on(&self, enabled: bool) {
        self.call_activity(
            jni_str!("cranposeSetKeepScreenOn"),
            jni_sig!("(Z)V"),
            &[enabled.into()],
        );
    }
    fn set_system_bar_icons(&self, icons: SystemBarIcons) {
        let icons: i32 = match icons {
            SystemBarIcons::FollowSystem => 0,
            SystemBarIcons::Dark => 1,
            SystemBarIcons::Light => 2,
        };
        self.call_activity(
            jni_str!("cranposeSetSystemBarIcons"),
            jni_sig!("(I)V"),
            &[icons.into()],
        );
    }
    fn platform_directories(&self) -> Option<PlatformDirectories> {
        self.directories.clone()
    }
    fn exit(&self) {
        if let Some(app) = &self.activity {
            let _ = super::finish::finish_activity(app);
        }
    }
    fn background(&self) {
        self.call_activity(jni_str!("cranposeMoveToBackground"), jni_sig!("()V"), &[]);
    }

    fn preferred_languages(&self) -> Vec<String> {
        let result = self.context.with_env(|env, context| {
            let mut lists = Vec::with_capacity(4);
            let mut last_error: Option<String> = None;
            let mut collect = |env: &mut Env<'_>, out: jni::errors::Result<String>| match out {
                Ok(tags) if !tags.is_empty() => lists.push(tags),
                Ok(_) => {}
                Err(error) => {
                    clear_pending_android_jni_exception(env);
                    last_error = Some(error.to_string());
                }
            };
            // Keep the context's own configuration first (so any per-app
            // language override stays primary), then append the full device
            // system locale list: on Android 13+ an InputMethodService context
            // can expose only a single active locale while `LocaleManager` and
            // `Resources.getSystem()` still hold all system languages.
            let out = read_context_locales(env, context);
            collect(env, out);
            let out = read_locale_manager_system_locales(env, context);
            collect(env, out);
            let out = read_system_resources_locales(env);
            collect(env, out);
            let out = read_default_locale_list(env);
            collect(env, out);
            if lists.is_empty()
                && let Some(error) = last_error
            {
                return Err(error);
            }
            Ok(super::locale_list::merge_language_tags(
                lists.iter().map(String::as_str),
            ))
        });
        match result {
            Ok(tags) => tags,
            Err(error) => {
                log::warn!("could not read Android language preferences: {error}");
                Vec::new()
            }
        }
    }

    fn first_day_of_week(&self) -> Option<DayOfWeek> {
        let number = self.context.with_env(|env, _| {
            read_first_day_of_week(env).map_err(|error| {
                clear_pending_android_jni_exception(env);
                error.to_string()
            })
        });
        match number {
            Ok(number) => DayOfWeek::from_calendar_number(number),
            Err(error) => {
                log::warn!("could not read Android's first day of the week: {error}");
                None
            }
        }
    }

    fn local_utc_offset_secs(&self, unix_secs: i64) -> Option<i32> {
        let offset = self.context.with_env(|env, _| {
            read_local_utc_offset_secs(env, unix_secs).map_err(|error| {
                clear_pending_android_jni_exception(env);
                error.to_string()
            })
        });
        match offset {
            Ok(secs) => Some(secs),
            Err(error) => {
                log::warn!("could not read Android's local UTC offset: {error}");
                None
            }
        }
    }

    fn durable_save_deadline(&self) -> std::time::Duration {
        std::time::Duration::from_secs(2)
    }
}

// The ICU calendar follows the region of the default locale and the day that
// the person picked in the regional preferences of Android 14 and later.
fn read_first_day_of_week(env: &mut Env<'_>) -> jni::errors::Result<i32> {
    let class = env.find_class(jni_str!("android/icu/util/Calendar"))?;
    let calendar = env
        .call_static_method(
            class,
            jni_str!("getInstance"),
            jni_sig!("()Landroid/icu/util/Calendar;"),
            &[],
        )?
        .l()?;
    env.call_method(
        &calendar,
        jni_str!("getFirstDayOfWeek"),
        jni_sig!("()I"),
        &[],
    )?
    .i()
}

fn read_local_utc_offset_secs(env: &mut Env<'_>, unix_secs: i64) -> jni::errors::Result<i32> {
    let class = env.find_class(jni_str!("android/icu/util/TimeZone"))?;
    let tz = env
        .call_static_method(
            class,
            jni_str!("getDefault"),
            jni_sig!("()Landroid/icu/util/TimeZone;"),
            &[],
        )?
        .l()?;
    let offset_ms = env
        .call_method(
            &tz,
            jni_str!("getOffset"),
            jni_sig!("(J)I"),
            &[JValue::Long(unix_secs.saturating_mul(1000))],
        )?
        .i()?;
    Ok(offset_ms / 1000)
}

fn locale_list_tags(env: &mut Env<'_>, locales: &JObject<'_>) -> jni::errors::Result<String> {
    if locales.is_null() {
        return Ok(String::new());
    }
    let tags = env
        .call_method(
            locales,
            jni_str!("toLanguageTags"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    if tags.is_null() {
        return Ok(String::new());
    }
    JString::cast_local(env, tags)?.try_to_string(env)
}

fn resources_locale_tags(
    env: &mut Env<'_>,
    resources: &JObject<'_>,
) -> jni::errors::Result<String> {
    if resources.is_null() {
        return Ok(String::new());
    }
    let config = env
        .call_method(
            resources,
            jni_str!("getConfiguration"),
            jni_sig!("()Landroid/content/res/Configuration;"),
            &[],
        )?
        .l()?;
    let locales = env
        .call_method(
            &config,
            jni_str!("getLocales"),
            jni_sig!("()Landroid/os/LocaleList;"),
            &[],
        )?
        .l()?;
    locale_list_tags(env, &locales)
}

fn read_context_locales(env: &mut Env<'_>, context: &JObject<'_>) -> jni::errors::Result<String> {
    let resources = env
        .call_method(
            context,
            jni_str!("getResources"),
            jni_sig!("()Landroid/content/res/Resources;"),
            &[],
        )?
        .l()?;
    resources_locale_tags(env, &resources)
}

fn read_locale_manager_system_locales(
    env: &mut Env<'_>,
    context: &JObject<'_>,
) -> jni::errors::Result<String> {
    let service = env.new_string("locale")?;
    let manager = env
        .call_method(
            context,
            jni_str!("getSystemService"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Object;"),
            &[JValue::Object(service.as_ref())],
        )?
        .l()?;
    if manager.is_null() {
        return Ok(String::new());
    }
    let locales = env
        .call_method(
            &manager,
            jni_str!("getSystemLocales"),
            jni_sig!("()Landroid/os/LocaleList;"),
            &[],
        )?
        .l()?;
    locale_list_tags(env, &locales)
}

fn read_system_resources_locales(env: &mut Env<'_>) -> jni::errors::Result<String> {
    let class = env.find_class(jni_str!("android/content/res/Resources"))?;
    let resources = env
        .call_static_method(
            class,
            jni_str!("getSystem"),
            jni_sig!("()Landroid/content/res/Resources;"),
            &[],
        )?
        .l()?;
    resources_locale_tags(env, &resources)
}

fn read_default_locale_list(env: &mut Env<'_>) -> jni::errors::Result<String> {
    let class = env.find_class(jni_str!("android/os/LocaleList"))?;
    let locales = env
        .call_static_method(
            class,
            jni_str!("getDefault"),
            jni_sig!("()Landroid/os/LocaleList;"),
            &[],
        )?
        .l()?;
    locale_list_tags(env, &locales)
}

/// What the process is packaged as and where its files live.
struct Packaged {
    package: String,
    data: Option<PathBuf>,
    shared: Option<PathBuf>,
}

fn read_packaged(context: &AndroidContext) -> Result<Packaged, String> {
    context.with_env(|env, context| {
        let read = |env: &mut Env<'_>| -> jni::errors::Result<Packaged> {
            let package = env
                .call_method(
                    context,
                    jni_str!("getPackageName"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            let package = JString::cast_local(env, package)?.try_to_string(env)?;
            let files = env
                .call_method(
                    context,
                    jni_str!("getFilesDir"),
                    jni_sig!("()Ljava/io/File;"),
                    &[],
                )?
                .l()?;
            let external = env
                .call_method(
                    context,
                    jni_str!("getExternalFilesDir"),
                    jni_sig!("(Ljava/lang/String;)Ljava/io/File;"),
                    &[JValue::Object(&JObject::null())],
                )?
                .l()?;
            Ok(Packaged {
                package,
                data: absolute_path(env, &files)?,
                shared: absolute_path(env, &external)?,
            })
        };
        read(env).map_err(|error| {
            clear_pending_android_jni_exception(env);
            error.to_string()
        })
    })
}

/// The absolute path of the `java.io.File` `file`, when there is one.
fn absolute_path(env: &mut Env<'_>, file: &JObject<'_>) -> jni::errors::Result<Option<PathBuf>> {
    if file.is_null() {
        return Ok(None);
    }
    let path = env
        .call_method(
            file,
            jni_str!("getAbsolutePath"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    Ok(Some(PathBuf::from(
        JString::cast_local(env, path)?.try_to_string(env)?,
    )))
}

fn directories(data: PathBuf, shared: Option<PathBuf>) -> PlatformDirectories {
    let sandbox = data.parent().unwrap_or(&data);
    let cache = sandbox.join("cache");
    PlatformDirectories {
        config: data.join("config"),
        documents: Some(sandbox.join("files").join("documents")),
        temporary: cache.join("temporary"),
        cache,
        data,
        shared,
    }
}

/// Installs the host of a process that may have no activity: the
/// application id and its folders.
pub(crate) fn install_process(context: &'static AndroidContext) {
    let (package, directories) = match read_packaged(context) {
        Ok(Packaged {
            package,
            data,
            shared,
        }) => (Some(package), data.map(|data| directories(data, shared))),
        Err(error) => {
            log::warn!("cranpose: the Android package is unreadable: {error}");
            (None, None)
        }
    };
    if let Some(directories) = &directories {
        // SAFETY: set while the process starts, before the application's own
        // threads read the environment.
        unsafe {
            std::env::set_var("XDG_DATA_HOME", &directories.data);
        }
    }
    if let Some(package) = package
        && let Err(error) = set_application_id(&package)
    {
        log::warn!("cranpose: the Android package name is not a usable application id: {error}");
    }
    let host = PROCESS_HOST.get_or_init(|| AndroidHost {
        context,
        directories,
        activity: None,
    });
    set_host_controller(Arc::new(host.clone()));
    // A process started for a service draws too, such as a keyboard's.
    crate::pipeline_cache_file::publish();
}

// The app's unscoped internal files directory (`Context.getFilesDir()`),
// matching `AndroidApp::internal_data_path` and `CranposePipelines`.
pub(crate) fn internal_data_path() -> Option<PathBuf> {
    PROCESS_HOST
        .get()
        .and_then(|host| host.directories.as_ref())
        .map(|dirs| dirs.data.clone())
}

impl ScreenPrivacyBackend for AndroidHost {
    fn set_capture_protected(&self, protected: bool) {
        self.call_activity(
            jni_str!("cranposeSetScreenCaptureProtected"),
            jni_sig!("(Z)V"),
            &[protected.into()],
        );
    }

    fn supports_capture_protection(&self) -> bool {
        true
    }

    fn supports_screenshot_detection(&self) -> bool {
        true
    }
}

/// Gives the process host the activity `app` runs.
pub(crate) fn install_activity(app: android_activity::AndroidApp) {
    let Some(process) = PROCESS_HOST.get() else {
        log::error!("cranpose: the activity started before its process");
        return;
    };
    #[cfg(any(feature = "media-backend", feature = "video"))]
    super::media_session::set_activity(app.clone());
    let host = Arc::new(AndroidHost {
        activity: Some(app),
        ..process.clone()
    });
    set_host_controller(Arc::clone(&host) as cranpose_services::HostControllerRef);
    set_platform_screen_privacy(host);
    #[cfg(feature = "video")]
    crate::install_player();
}

#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnScreenshotCaptured(
    _env: EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
) {
    publish_screenshot_event(ScreenshotEvent::now());
}

#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnBackGesture(
    _env: EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    kind: jni::sys::jint,
    progress: jni::sys::jfloat,
    edge: jni::sys::jint,
) {
    use cranpose_services::{BackEdge, BackEvent, BackGesture};
    const STARTED: jni::sys::jint = 0;
    const PROGRESSED: jni::sys::jint = 1;
    // `BackEvent.EDGE_RIGHT`.
    const EDGE_RIGHT: jni::sys::jint = 1;
    if !cranpose_services::back_interception_enabled() {
        return;
    }
    let event = BackEvent {
        progress,
        edge: if edge == EDGE_RIGHT {
            BackEdge::Right
        } else {
            BackEdge::Left
        },
    };
    cranpose_services::push_back_gesture(match kind {
        STARTED => BackGesture::Started(event),
        PROGRESSED => BackGesture::Progressed(event),
        _ => BackGesture::Cancelled,
    });
}

#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnBackInvoked(
    _env: EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
) -> jni::sys::jboolean {
    if cranpose_services::back_interception_enabled() {
        cranpose_services::push_back_request();
        true
    } else {
        false
    }
}

#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnSurfaceBorder(
    _env: EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    left: jni::sys::jint,
    top: jni::sys::jint,
) {
    surface_border::set(SurfaceBorder::Exact { left, top });
}

#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnSurfaceFrame(
    _env: EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    width: jni::sys::jint,
    height: jni::sys::jint,
) {
    surface_border::set(SurfaceBorder::Frame { width, height });
}

#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOpenSurface<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: jni::objects::JClass<'local>,
    surface: JObject<'local>,
) {
    let window = env
        .with_env(|env| -> jni::errors::Result<_> {
            Ok(super::jni::native_window_from_surface(env, surface))
        })
        .into_outcome();
    if let jni::Outcome::Ok(Ok(window)) = window {
        super::early_composition::open_surface_on(window);
    }
}
