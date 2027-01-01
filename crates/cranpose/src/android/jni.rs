#![expect(unsafe_code, reason = "JNI and NDK calls into the Android system")]

use std::sync::{Arc, OnceLock};

use jni::{
    Env, EnvUnowned, JavaVM, NativeMethod, Outcome,
    ids::{JMethodID, JStaticMethodID},
    jni_sig, jni_str,
    objects::{Global, JClass, JObject, JString, JValue},
    signature::{JavaType, MethodSignature},
    sys::{jfloat, jint, jlong},
};
use ndk::native_window::NativeWindow;

use super::overlay_window::{
    AndroidOverlayEventQueue, AndroidOverlayEventQueueHandle, AndroidOverlayPointerAction,
    AndroidOverlayWindowEvent,
};

pub(crate) fn with_android_activity_env<T, F>(
    app: &android_activity::AndroidApp,
    f: F,
) -> Result<T, String>
where
    F: for<'local> FnOnce(&mut Env<'local>, JObject<'local>) -> Result<T, String>,
{
    let vm = JavaVM::singleton()
        .map_err(|error| format!("Android JavaVM is not available on android_main: {error}"))?;
    vm.attach_current_thread(|env| -> jni::errors::Result<Result<T, String>> {
        let raw_activity_global = app.activity_as_ptr() as jni::sys::jobject;
        // SAFETY: android-activity owns this unowned global Activity reference for the
        // AndroidApp lifetime. The cast borrows it without taking deletion ownership;
        // new_local_ref creates the scoped local reference used by this JNI call chain.
        let activity_global = unsafe { env.as_cast_raw::<JObject>(&raw_activity_global)? };
        let activity = env.new_local_ref(activity_global.as_ref())?;
        Ok(f(env, activity))
    })
    .map_err(|error| format!("failed to access Android JNI environment: {error}"))?
}

/// Runs `run` with the activity and a Cranpose Java class, clearing any Java
/// exception it leaves.
pub(crate) fn call_cranpose_class<T>(
    app: &android_activity::AndroidApp,
    class: &'static CachedClass,
    run: impl for<'local> FnOnce(
        &mut Env<'local>,
        &JObject<'local>,
        &'static JClass<'static>,
    ) -> jni::errors::Result<T>,
) -> Result<T, String> {
    with_android_activity_env(app, |env, activity| class.run(env, &activity, run))
}

struct CachedClassLoader {
    loader: Global<JObject<'static>>,
    load_class: JMethodID,
}

static CLASS_LOADER: OnceLock<CachedClassLoader> = OnceLock::new();

const LOAD_CLASS_SIGNATURE: MethodSignature<'static, 'static> =
    jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;");

// The `static native` methods of one Java class, each with the Rust function
// of its name. `native_method!` compares the types of the function with the
// signature that it writes for Java.
macro_rules! natives {
    ($(fn $name:ident($($argument:tt)*) $(-> $answer:ident)?;)+) => {
        || const {
            &[$(::jni::native_method! {
                static raw fn $name($($argument)*) $(-> $answer)?
            }),+]
        }
    };
}
pub(crate) use natives;

// One Java class of the framework, loaded at its first use. The global
// reference keeps the class loaded, so a `JStaticMethodID` of it stays valid.
pub(crate) struct CachedClass {
    name: &'static str,
    natives: fn() -> &'static [NativeMethod<'static>],
    global: OnceLock<Global<JClass<'static>>>,
}

impl CachedClass {
    pub(crate) const fn new(name: &'static str) -> Self {
        Self::with_natives(name, || &[])
    }

    // A class whose Java code calls `natives` of this library. Its first use
    // registers them, so an app links them with the service that they serve.
    pub(crate) const fn with_natives(
        name: &'static str,
        natives: fn() -> &'static [NativeMethod<'static>],
    ) -> Self {
        Self {
            name,
            natives,
            global: OnceLock::new(),
        }
    }

    // The class, through the class loader of `owner`: `FindClass` on a
    // thread that Java did not start sees the classes of the system alone.
    pub(crate) fn resolve(
        &self,
        env: &mut Env<'_>,
        owner: &JObject<'_>,
    ) -> Result<&JClass<'static>, String> {
        if let Some(class) = self.global.get() {
            return Ok(class.as_ref());
        }
        let local = load_java_class(env, owner, self.name)?;
        register_natives(env, &local, (self.natives)())
            .map_err(|error| jni_failure(env, "RegisterNatives", error))?;
        let global = env
            .new_global_ref(local)
            .map_err(|error| jni_failure(env, "NewGlobalRef", error))?;
        Ok(self.global.get_or_init(|| global).as_ref())
    }

    // Runs `run` with the class, clearing any Java exception it leaves.
    fn run<'local, T>(
        &'static self,
        env: &mut Env<'local>,
        owner: &JObject<'local>,
        run: impl FnOnce(
            &mut Env<'local>,
            &JObject<'local>,
            &'static JClass<'static>,
        ) -> jni::errors::Result<T>,
    ) -> Result<T, String> {
        let class = self.resolve(env, owner)?;
        run(env, owner, class).map_err(|error| map_jni_error(env, error))
    }
}

fn register_natives(
    env: &mut Env<'_>,
    class: &JClass<'_>,
    natives: &[NativeMethod<'static>],
) -> jni::errors::Result<()> {
    if natives.is_empty() {
        return Ok(());
    }
    // SAFETY: `natives!` alone writes these lists. `native_method!` in it
    // checks the types of each function and that a static method calls it.
    unsafe { env.register_native_methods(class, natives) }
}

// Process-wide cache for one static JNI method bound to a pinned `CachedClass`.
pub(crate) struct CachedStaticMethod {
    class: &'static CachedClass,
    name: &'static jni::strings::JNIStr,
    signature: MethodSignature<'static, 'static>,
    id: OnceLock<JStaticMethodID>,
}

impl CachedStaticMethod {
    pub(crate) const fn new(
        class: &'static CachedClass,
        name: &'static jni::strings::JNIStr,
        signature: MethodSignature<'static, 'static>,
    ) -> Self {
        Self {
            class,
            name,
            signature,
            id: OnceLock::new(),
        }
    }

    fn resolve<'local>(
        &self,
        env: &mut Env<'local>,
        owner: &JObject<'local>,
    ) -> Result<(&'static JClass<'static>, JStaticMethodID), String> {
        let class = self.class.resolve(env, owner)?;
        let id = match self.id.get().copied() {
            Some(id) => id,
            None => {
                let id = env
                    .get_static_method_id(class, self.name, &self.signature)
                    .map_err(|error| map_jni_error(env, error))?;
                *self.id.get_or_init(|| id)
            }
        };
        Ok((class, id))
    }

    // Invokes the cached static method without repeating class lookup, method
    // reflection, or heap argument packing. Object arguments must match
    // `self.signature`.
    pub(crate) fn call<'local, const N: usize>(
        &self,
        env: &mut Env<'local>,
        owner: &JObject<'local>,
        args: [JValue<'_>; N],
    ) -> Result<jni::JValueOwned<'local>, String> {
        if !args_match_signature(&self.signature, &args) {
            return Err(jni::errors::Error::InvalidArgList((&self.signature).into()).to_string());
        }
        let (class, id) = self.resolve(env, owner)?;
        let raw_args = args.map(|value| value.as_jni());
        // SAFETY: `id` was fetched from `class` with `self.signature`,
        // `class` stays rooted in a static `CachedClass` for the process lifetime,
        // `args_match_signature` verified arity and primitive-vs-object tags
        // against `self.signature`, and `args` keeps every object argument live
        // across the JNI call.
        unsafe { env.call_static_method_unchecked(class, id, self.signature.ret(), &raw_args) }
            .map_err(|error| map_jni_error(env, error))
    }
}

fn args_match_signature(signature: &MethodSignature<'_, '_>, args: &[JValue<'_>]) -> bool {
    let expected = signature.args();
    expected.len() == args.len()
        && expected.iter().zip(args).all(|(exp, act)| match exp {
            JavaType::Primitive(primitive) => act.primitive_type() == Some(*primitive),
            JavaType::Object | JavaType::Array => act.primitive_type().is_none(),
        })
}

pub(crate) fn map_jni_error(env: &mut Env<'_>, error: jni::errors::Error) -> String {
    clear_pending_android_jni_exception(env);
    error.to_string()
}

/// The application's `Context`, which outlives every activity and exists
/// also in a process the system started for a service, with no activity.
pub(crate) struct AndroidContext(Global<JObject<'static>>);

impl AndroidContext {
    /// Holds the application context that `context` belongs to.
    pub(crate) fn new(env: &mut Env<'_>, context: &JObject<'_>) -> Result<Self, String> {
        env.call_method(
            context,
            jni_str!("getApplicationContext"),
            jni_sig!("()Landroid/content/Context;"),
            &[],
        )
        .and_then(jni::JValueOwned::l)
        .and_then(|application| env.new_global_ref(application))
        .map(Self)
        .map_err(|error| {
            clear_pending_android_jni_exception(env);
            format!("the application context is not available: {error}")
        })
    }

    /// The JNI reference to the context, valid while `self` lives.
    pub(crate) fn raw(&self) -> jni::sys::jobject {
        self.0.as_raw()
    }

    /// Holds the application context of the activity `app` runs.
    pub(crate) fn of_activity(app: &android_activity::AndroidApp) -> Result<Self, String> {
        with_android_activity_env(app, |env, activity| Self::new(env, &activity))
    }

    /// Runs `run` with the context on this thread's JNI environment.
    pub(crate) fn with_env<T>(
        &self,
        run: impl for<'local> FnOnce(&mut Env<'local>, &JObject<'local>) -> Result<T, String>,
    ) -> Result<T, String> {
        JavaVM::singleton()
            .map_err(|error| format!("the Android JavaVM is not available: {error}"))?
            .attach_current_thread(|env| -> jni::errors::Result<Result<T, String>> {
                Ok(run(env, self.0.as_obj()))
            })
            .map_err(|error| format!("failed to access Android JNI environment: {error}"))?
    }

    // Loads a class that the system starts by itself, so its native methods
    // are there before its first call.
    pub(crate) fn prepare(&self, class: &'static CachedClass) {
        if let Err(error) = self.call_class(class, |_, _, _| Ok(())) {
            log::error!("{} has no native methods: {error}", class.name);
        }
    }

    /// Runs `run` with the context and a Cranpose Java class, clearing any
    /// Java exception it leaves.
    pub(crate) fn call_class<T>(
        &self,
        class: &'static CachedClass,
        run: impl for<'local> FnOnce(
            &mut Env<'local>,
            &JObject<'local>,
            &'static JClass<'static>,
        ) -> jni::errors::Result<T>,
    ) -> Result<T, String> {
        self.with_env(|env, context| class.run(env, context, run))
    }
}

/// Calls the static method `name(Activity)` of a Cranpose Java class.
pub(crate) fn call_cranpose_activity_method(
    app: &android_activity::AndroidApp,
    class: &'static CachedClass,
    name: &'static jni::strings::JNIStr,
) -> Result<(), String> {
    call_cranpose_class(app, class, |env, activity, class| {
        env.call_static_method(
            class,
            name,
            jni::jni_sig!("(Landroid/app/Activity;)V"),
            &[JValue::Object(activity)],
        )
        .map(|_| ())
    })
}

pub(crate) fn decode_jni_string(env: &mut EnvUnowned<'_>, value: JString<'_>) -> Option<String> {
    match env
        .with_env(|env| -> jni::errors::Result<String> { value.try_to_string(env) })
        .into_outcome()
    {
        Outcome::Ok(text) => Some(text),
        Outcome::Err(_) | Outcome::Panic(_) => None,
    }
}

// The private notification receiver invokes this symbol by its Java name.
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeNotificationResponse_nativeRespond<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: JString<'local>,
    action: JString<'local>,
    reply: JString<'local>,
) {
    use cranpose_services::{NotificationResponse, publish_notification_response};
    let Some(notification_id) = decode_jni_string(&mut env, id) else {
        return;
    };
    let Some(action_id) = decode_jni_string(&mut env, action) else {
        return;
    };
    let text = if reply.is_null() {
        None
    } else {
        let Some(text) = decode_jni_string(&mut env, reply) else {
            return;
        };
        Some(text)
    };
    publish_notification_response(NotificationResponse {
        notification_id,
        action_id,
        text,
    });
    super::services::wake_native_loop();
}

pub(crate) fn clear_pending_android_jni_exception(env: &mut Env<'_>) {
    if env.exception_check() {
        env.exception_describe();
        env.exception_clear();
    }
}

// The activity's resources and the configuration they currently follow.
// The configuration that android-activity reports comes from the
// AssetManager NativeActivity took at creation, and that one keeps the
// values of that moment: a night mode switch while the app runs, for one,
// shows only here.
pub(crate) fn activity_configuration<'local>(
    env: &mut Env<'local>,
    activity: &JObject<'local>,
) -> Result<(JObject<'local>, JObject<'local>), String> {
    let resources = env
        .call_method(
            activity,
            jni_str!("getResources"),
            jni_sig!("()Landroid/content/res/Resources;"),
            &[],
        )
        .and_then(jni::JValueOwned::l)
        .map_err(|error| jni_failure(env, "Activity.getResources", error))?;
    let configuration = env
        .call_method(
            &resources,
            jni_str!("getConfiguration"),
            jni_sig!("()Landroid/content/res/Configuration;"),
            &[],
        )
        .and_then(jni::JValueOwned::l)
        .map_err(|error| jni_failure(env, "Resources.getConfiguration", error))?;
    Ok((resources, configuration))
}

// Clears the Java exception that `what` left and names the failure.
pub(crate) fn jni_failure(env: &mut Env<'_>, what: &str, error: jni::errors::Error) -> String {
    clear_pending_android_jni_exception(env);
    format!("{what} failed: {error}")
}

fn cached_class_loader(
    env: &mut Env<'_>,
    owner: &JObject<'_>,
) -> jni::errors::Result<&'static CachedClassLoader> {
    if let Some(cached) = CLASS_LOADER.get() {
        return Ok(cached);
    }
    let loader = env
        .call_method(
            owner,
            jni_str!("getClassLoader"),
            jni_sig!("()Ljava/lang/ClassLoader;"),
            &[],
        )
        .and_then(jni::JValueOwned::l)?;
    let loader_class = env.get_object_class(&loader)?;
    let load_class =
        env.get_method_id(&loader_class, jni_str!("loadClass"), &LOAD_CLASS_SIGNATURE)?;
    let loader = env.new_global_ref(loader)?;
    Ok(CLASS_LOADER.get_or_init(|| CachedClassLoader { loader, load_class }))
}

fn load_java_class<'local>(
    env: &mut Env<'local>,
    owner: &JObject<'_>,
    class_name: &str,
) -> Result<JClass<'local>, String> {
    let class_name_string = env
        .new_string(class_name.replace('/', "."))
        .map_err(|error| {
            clear_pending_android_jni_exception(env);
            format!("failed to create Java class name for {class_name}: {error}")
        })?;
    let class_name_string = JObject::from(class_name_string);

    let class = cached_class_loader(env, owner)
        .and_then(|cached| {
            let arg = JValue::Object(&class_name_string);
            // SAFETY: `cached.load_class` was resolved on `cached.loader`'s class
            // with `LOAD_CLASS_SIGNATURE`, `cached.loader` stays rooted in
            // `CLASS_LOADER` for the process lifetime, and `arg` holds a live
            // local `java.lang.String` reference across the JNI call.
            unsafe {
                env.call_method_unchecked(
                    cached.loader.as_obj(),
                    cached.load_class,
                    LOAD_CLASS_SIGNATURE.ret(),
                    &[arg.as_jni()],
                )
            }
            .and_then(jni::JValueOwned::l)
        })
        .map_err(|error| {
            clear_pending_android_jni_exception(env);
            format!(
                "failed to load Android helper class {class_name}; include cranpose/android/java in the Android source set: {error}"
            )
        })?;

    env.cast_local::<JClass>(class).map_err(|error| {
        clear_pending_android_jni_exception(env);
        format!("Android helper {class_name} did not resolve to a Java class: {error}")
    })
}

pub(crate) fn native_window_from_surface(
    env: &mut Env<'_>,
    surface: JObject<'_>,
) -> Result<NativeWindow, String> {
    // SAFETY: Java calls this with the current JNI environment and a live
    // android.view.Surface from SurfaceHolder.
    unsafe { NativeWindow::from_surface(env.get_raw().cast(), surface.as_raw()) }.ok_or_else(|| {
        clear_pending_android_jni_exception(env);
        "the android.view.Surface has no ANativeWindow".to_string()
    })
}

pub(crate) fn release_android_overlay_event_queue_handle(handle: AndroidOverlayEventQueueHandle) {
    release_android_overlay_event_queue_handle_raw(handle.raw());
}

fn release_android_overlay_event_queue_handle_raw(handle: jlong) {
    if handle == 0 {
        return;
    }

    // SAFETY: AndroidOverlayEventQueueHandle values are created by
    // Arc::into_raw in android_overlay_window and released exactly once by the
    // Java overlay helper or by Rust when show() did not transfer ownership.
    unsafe {
        drop(Arc::from_raw(
            handle as usize as *const AndroidOverlayEventQueue,
        ));
    }
}

fn push_overlay_event_for_handle(handle: jlong, event: AndroidOverlayWindowEvent) {
    if handle == 0 {
        log::warn!(
            "dropped Android overlay event because the Java callback carried no queue handle"
        );
        return;
    }

    // SAFETY: The Java overlay helper stores a handle retained from an
    // Arc<AndroidOverlayEventQueue> and releases it only after the overlay is
    // disposed on the Android UI thread. Callbacks are ignored after disposal.
    let Some(queue) = (unsafe { (handle as usize as *const AndroidOverlayEventQueue).as_ref() })
    else {
        log::warn!("dropped Android overlay event because the queue handle was invalid");
        return;
    };
    queue.push(event);
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeOverlayWindow_nativeOverlayCreateFailed<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    queue_handle: jlong,
    message: JString<'local>,
) {
    let message = match env
        .with_env(|env| -> jni::errors::Result<String> { message.try_to_string(env) })
        .into_outcome()
    {
        Outcome::Ok(message) => message,
        Outcome::Err(_) | Outcome::Panic(_) => "Android overlay window creation failed".to_string(),
    };
    push_overlay_event_for_handle(
        queue_handle,
        AndroidOverlayWindowEvent::CreateFailed(message),
    );
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeOverlayWindow_nativeOverlaySurfaceChanged<
    'local,
>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    queue_handle: jlong,
    surface: JObject<'local>,
    width: jint,
    height: jint,
) {
    match env
        .with_env(|env| -> jni::errors::Result<Result<NativeWindow, String>> {
            Ok(native_window_from_surface(env, surface))
        })
        .into_outcome()
    {
        Outcome::Ok(Ok(native_window)) if width > 0 && height > 0 => {
            push_overlay_event_for_handle(
                queue_handle,
                AndroidOverlayWindowEvent::SurfaceChanged {
                    native_window,
                    width: width as u32,
                    height: height as u32,
                },
            );
        }
        Outcome::Ok(Ok(_)) => {}
        Outcome::Ok(Err(message)) => {
            push_overlay_event_for_handle(
                queue_handle,
                AndroidOverlayWindowEvent::CreateFailed(message),
            );
        }
        Outcome::Err(error) => {
            push_overlay_event_for_handle(
                queue_handle,
                AndroidOverlayWindowEvent::CreateFailed(format!(
                    "failed to access Android overlay Surface: {error}"
                )),
            );
        }
        Outcome::Panic(_) => {
            push_overlay_event_for_handle(
                queue_handle,
                AndroidOverlayWindowEvent::CreateFailed(
                    "failed to access Android overlay Surface".to_string(),
                ),
            );
        }
    }
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeOverlayWindow_nativeOverlaySurfaceDestroyed(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    queue_handle: jlong,
) {
    push_overlay_event_for_handle(queue_handle, AndroidOverlayWindowEvent::SurfaceDestroyed);
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeOverlayWindow_nativeOverlayPointer(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    queue_handle: jlong,
    action: jint,
    x: jfloat,
    y: jfloat,
) {
    let action = match action {
        0 | 5 => AndroidOverlayPointerAction::Down,
        1 | 6 => AndroidOverlayPointerAction::Up,
        2 => AndroidOverlayPointerAction::Move,
        3 => AndroidOverlayPointerAction::Cancel,
        _ => return,
    };
    push_overlay_event_for_handle(
        queue_handle,
        AndroidOverlayWindowEvent::Pointer { action, x, y },
    );
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeOverlayWindow_nativeOverlayReleaseQueue(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    queue_handle: jlong,
) {
    release_android_overlay_event_queue_handle_raw(queue_handle);
}
