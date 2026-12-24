use std::sync::{Mutex, OnceLock, PoisonError};

use jni::{
    Env, JavaVM, jni_sig, jni_str,
    objects::{Global, JClass, JObject},
    refs::Weak,
};

use super::java_class::{CachedClass, clear_pending_android_jni_exception, jni_failure};

static CONTEXT: OnceLock<AndroidContext> = OnceLock::new();
// The activity that started last. The weak reference lets a closed one go.
static ACTIVITY: Mutex<Option<Weak<JObject<'static>>>> = Mutex::new(None);

// Keeps the application context that the process started with.
pub fn install_context(context: AndroidContext) -> &'static AndroidContext {
    CONTEXT.get_or_init(|| context)
}

// The application context that the process started with.
//
// Never inlined, as `present_activity` is not, so no function of a service
// names `CONTEXT` or `ACTIVITY` beside a static of that service. LLVM joins
// statics that one function names into one, and the linker then keeps the
// service in every app that was built without LTO.
#[inline(never)]
pub fn context() -> Option<&'static AndroidContext> {
    CONTEXT.get()
}

// Runs `run` with the application context and a Cranpose Java class.
pub(super) fn call_class<T>(
    class: &'static CachedClass,
    run: impl for<'local> FnOnce(
        &mut Env<'local>,
        &JObject<'local>,
        &'static JClass<'static>,
    ) -> jni::errors::Result<T>,
) -> Result<T, String> {
    context()
        .ok_or("the process has no application context")?
        .call_class(class, run)
}

// Keeps the activity that starts, for the services that need a window.
pub fn install_activity(env: &mut Env<'_>, activity: &JObject<'_>) -> Result<(), String> {
    let activity = env
        .new_weak_ref(activity)
        .map_err(|error| jni_failure(env, "NewWeakGlobalRef", error))?;
    *ACTIVITY.lock().unwrap_or_else(PoisonError::into_inner) = Some(activity);
    Ok(())
}

// Runs `run` with the present activity and a Cranpose Java class.
pub(super) fn call_activity_class<T>(
    class: &'static CachedClass,
    run: impl for<'local> FnOnce(
        &mut Env<'local>,
        &JObject<'local>,
        &'static JClass<'static>,
    ) -> jni::errors::Result<T>,
) -> Result<T, String> {
    with_attached_env(|env| {
        let activity = present_activity(env)?;
        class.run(env, &activity, run)
    })
}

#[inline(never)]
fn present_activity<'local>(env: &mut Env<'local>) -> Result<JObject<'local>, String> {
    let present = ACTIVITY.lock().unwrap_or_else(PoisonError::into_inner);
    let present = present.as_ref().ok_or("no activity has started")?;
    present
        .upgrade_local(env)
        .map_err(|error| jni_failure(env, "NewLocalRef", error))?
        .ok_or_else(|| "the activity is closed".to_owned())
}

fn with_attached_env<T>(
    run: impl for<'local> FnOnce(&mut Env<'local>) -> Result<T, String>,
) -> Result<T, String> {
    JavaVM::singleton()
        .map_err(|error| format!("the Android JavaVM is not available: {error}"))?
        .attach_current_thread(|env| -> jni::errors::Result<Result<T, String>> { Ok(run(env)) })
        .map_err(|error| format!("failed to access Android JNI environment: {error}"))?
}

// The application's `Context`, which outlives every activity and exists
// also in a process the system started for a service, with no activity.
pub struct AndroidContext(Global<JObject<'static>>);

impl AndroidContext {
    // Holds the application context that `context` belongs to.
    pub fn new(env: &mut Env<'_>, context: &JObject<'_>) -> Result<Self, String> {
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

    // The JNI reference to the context, valid while `self` lives.
    pub fn raw(&self) -> jni::sys::jobject {
        self.0.as_raw()
    }

    // Runs `run` with the context on this thread's JNI environment.
    pub fn with_env<T>(
        &self,
        run: impl for<'local> FnOnce(&mut Env<'local>, &JObject<'local>) -> Result<T, String>,
    ) -> Result<T, String> {
        with_attached_env(|env| run(env, self.0.as_obj()))
    }

    // Loads a class that the system starts by itself, so its native methods
    // are there before its first call.
    pub fn prepare(&self, class: &'static CachedClass) {
        if let Err(error) = self.call_class(class, |_, _, _| Ok(())) {
            log::error!("{} has no native methods: {error}", class.name);
        }
    }

    // Runs `run` with the context and a Cranpose Java class, clearing any
    // Java exception it leaves.
    pub fn call_class<T>(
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
