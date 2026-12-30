//! WebAuthn passkeys on Android 14+ through `CranposePasskeys`, carried only
//! when the application's build script declares `Use::passkeys()`.

use std::sync::Arc;

use cranpose_services::{
    PasskeyAvailability, PasskeyError, PasskeyProvider, PasskeyRequest, finish_passkey_assertion,
    finish_passkey_registration, set_platform_passkey_provider,
};
use jni::{
    EnvUnowned, Outcome, jni_sig, jni_str,
    objects::{JClass, JObject, JString, JValue},
    sys::{jint, jlong},
};

use super::{
    jni::{CachedClass, call_cranpose_class, natives},
    passkeys_wire::{assertion_outcome, availability, registration_outcome},
};
use crate::capabilities::Backend;

static PASSKEYS_CLASS: CachedClass = CachedClass::with_natives(
    "dev/cranpose/android/CranposePasskeys",
    natives! {
        fn native_on_passkey_registration_result(request: jlong, kind: jint, payload: JString);
        fn native_on_passkey_assertion_result(request: jlong, kind: jint, payload: JString);
    },
);

#[doc(hidden)]
pub const PASSKEYS: Backend = Backend::new(|host| {
    if let Some(app) = host.activity() {
        set_platform_passkey_provider(Some(Arc::new(AndroidPasskeys { app })));
    }
});

struct AndroidPasskeys {
    app: android_activity::AndroidApp,
}

impl PasskeyProvider for AndroidPasskeys {
    fn availability(&self) -> PasskeyAvailability {
        let code = call_cranpose_class(&self.app, &PASSKEYS_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposePasskeysAvailability"),
                jni_sig!("(Landroid/app/Activity;)I"),
                &[JValue::Object(activity)],
            )
            .and_then(jni::JValueOwned::i)
        });
        match code {
            Ok(code) => availability(code),
            Err(error) => {
                log::warn!("cranpose: passkey availability could not be read: {error}");
                PasskeyAvailability::Unsupported
            }
        }
    }

    fn register(&self, request: PasskeyRequest, options_json: &str) {
        if let Err(error) =
            self.invoke_prompt(jni_str!("cranposePasskeysRegister"), request, options_json)
        {
            log::warn!("cranpose: passkey registration prompt did not open: {error}");
            finish_passkey_registration(request, Err(PasskeyError::Failed(error)));
        }
    }

    fn authenticate(&self, request: PasskeyRequest, options_json: &str) {
        if let Err(error) = self.invoke_prompt(
            jni_str!("cranposePasskeysAuthenticate"),
            request,
            options_json,
        ) {
            log::warn!("cranpose: passkey sign-in prompt did not open: {error}");
            finish_passkey_assertion(request, Err(PasskeyError::Failed(error)));
        }
    }
}

impl AndroidPasskeys {
    fn invoke_prompt(
        &self,
        method: &jni::strings::JNIStr,
        request: PasskeyRequest,
        options_json: &str,
    ) -> Result<(), String> {
        call_cranpose_class(&self.app, &PASSKEYS_CLASS, |env, activity, class| {
            let options = env.new_string(options_json)?;
            let options: &JObject = options.as_ref();
            env.call_static_method(
                class,
                method,
                jni_sig!("(Landroid/app/Activity;JLjava/lang/String;)V"),
                &[
                    JValue::Object(activity),
                    JValue::Long(request.id().cast_signed()),
                    JValue::Object(options),
                ],
            )
            .and_then(jni::JValueOwned::v)
        })
    }
}

fn read_jni_payload<'local>(env: &mut EnvUnowned<'local>, payload: JString<'local>) -> String {
    match env
        .with_env(|env| payload.try_to_string(env))
        .into_outcome()
    {
        Outcome::Ok(s) => s,
        _ => String::new(),
    }
}

fn native_on_passkey_registration_result<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    request: jlong,
    kind: jint,
    payload: JString<'local>,
) {
    let text = read_jni_payload(&mut env, payload);
    finish_passkey_registration(
        PasskeyRequest::from_id(request.cast_unsigned()),
        registration_outcome(kind, &text),
    );
    super::services::wake_native_loop();
}

fn native_on_passkey_assertion_result<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    request: jlong,
    kind: jint,
    payload: JString<'local>,
) {
    let text = read_jni_payload(&mut env, payload);
    finish_passkey_assertion(
        PasskeyRequest::from_id(request.cast_unsigned()),
        assertion_outcome(kind, &text),
    );
    super::services::wake_native_loop();
}
