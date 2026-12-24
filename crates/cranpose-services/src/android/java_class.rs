#![expect(unsafe_code, reason = "JNI calls with cached classes and methods")]

use std::sync::OnceLock;

use jni::{
    Env, EnvUnowned, NativeMethod, Outcome,
    ids::{JMethodID, JStaticMethodID},
    jni_sig, jni_str,
    objects::{Global, JClass, JObject, JString, JValue},
    signature::{JavaType, MethodSignature},
};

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
#[doc(hidden)]
#[macro_export]
macro_rules! natives {
    ($(fn $name:ident($($argument:tt)*) $(-> $answer:ident)?;)+) => {
        || const {
            &[$(::jni::native_method! {
                static raw fn $name($($argument)*) $(-> $answer)?
            }),+]
        }
    };
}

// One Java class of the framework, loaded at its first use. The global
// reference keeps the class loaded, so a `JStaticMethodID` of it stays valid.
pub struct CachedClass {
    pub(super) name: &'static str,
    natives: fn() -> &'static [NativeMethod<'static>],
    global: OnceLock<Global<JClass<'static>>>,
}

impl CachedClass {
    pub const fn new(name: &'static str) -> Self {
        Self::with_natives(name, || &[])
    }

    // A class whose Java code calls `natives` of this library. Its first use
    // registers them, so an app links them with the service that they serve.
    pub const fn with_natives(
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
    pub fn resolve(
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
    pub fn run<'local, T>(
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
pub struct CachedStaticMethod {
    class: &'static CachedClass,
    name: &'static jni::strings::JNIStr,
    signature: MethodSignature<'static, 'static>,
    id: OnceLock<JStaticMethodID>,
}

impl CachedStaticMethod {
    pub const fn new(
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
    pub fn call<'local, const N: usize>(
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

pub fn map_jni_error(env: &mut Env<'_>, error: jni::errors::Error) -> String {
    clear_pending_android_jni_exception(env);
    error.to_string()
}

// Clears the Java exception that `what` left and names the failure.
pub fn jni_failure(env: &mut Env<'_>, what: &str, error: jni::errors::Error) -> String {
    clear_pending_android_jni_exception(env);
    format!("{what} failed: {error}")
}

pub fn clear_pending_android_jni_exception(env: &mut Env<'_>) {
    if env.exception_check() {
        env.exception_describe();
        env.exception_clear();
    }
}

pub fn decode_jni_string(env: &mut EnvUnowned<'_>, value: JString<'_>) -> Option<String> {
    match env
        .with_env(|env| -> jni::errors::Result<String> { value.try_to_string(env) })
        .into_outcome()
    {
        Outcome::Ok(text) => Some(text),
        Outcome::Err(_) | Outcome::Panic(_) => None,
    }
}

// The text of `value`, a `String` that Java returned, or `None` for null.
pub fn nullable_string<'local>(
    env: &mut Env<'local>,
    value: JObject<'local>,
) -> jni::errors::Result<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    JString::cast_local(env, value)?
        .try_to_string(env)
        .map(Some)
}

// The text of a Java string, or `None` for null and for an empty one.
pub(super) fn decode_optional_string(
    env: &mut EnvUnowned<'_>,
    value: JString<'_>,
) -> Option<String> {
    if value.is_null() {
        return None;
    }
    decode_jni_string(env, value).filter(|text| !text.is_empty())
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
