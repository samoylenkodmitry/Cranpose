//! Asking the owner to unlock on Android, through `CranposeDeviceAuth`,
//! which an application carries only when its build script declares
//! `Use::device_auth`. Android 10 and newer show `BiometricPrompt` with the
//! screen lock allowed; Android 9 and older show the confirm-credential
//! screen.

use std::sync::Arc;

use cranpose_services::{
    DeviceAuthAvailability, DeviceAuthOutcome, DeviceAuthRequest, DeviceAuthenticator,
    finish_device_auth, set_platform_device_authenticator,
};
use jni::{
    EnvUnowned, jni_sig, jni_str,
    objects::{JClass, JObject, JValue},
    sys::{jint, jlong},
};

use super::{
    device_auth_wire::{availability, outcome},
    jni::{CachedClass, call_cranpose_class, natives},
};
use crate::capabilities::Backend;

static DEVICE_AUTH_CLASS: CachedClass = CachedClass::with_natives(
    "dev/cranpose/android/CranposeDeviceAuth",
    natives! {
        fn native_on_device_auth_result(request: jlong, kind: jint, code: jint);
    },
);

#[doc(hidden)]
pub const DEVICE_AUTH: Backend = Backend::new(|host| {
    if let Some(app) = host.activity() {
        set_platform_device_authenticator(Some(Arc::new(AndroidDeviceAuth { app })));
    }
});

struct AndroidDeviceAuth {
    app: android_activity::AndroidApp,
}

impl DeviceAuthenticator for AndroidDeviceAuth {
    fn availability(&self) -> DeviceAuthAvailability {
        let code = call_cranpose_class(&self.app, &DEVICE_AUTH_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeDeviceAuthAvailability"),
                jni_sig!("(Landroid/app/Activity;)I"),
                &[JValue::Object(activity)],
            )
            .and_then(jni::JValueOwned::i)
        });
        match code {
            Ok(code) => availability(code),
            Err(error) => {
                log::warn!("cranpose: the device unlock could not be read: {error}");
                DeviceAuthAvailability::Unsupported
            }
        }
    }

    fn authenticate(&self, request: DeviceAuthRequest, reason: &str) {
        let shown = call_cranpose_class(&self.app, &DEVICE_AUTH_CLASS, |env, activity, class| {
            let reason = env.new_string(reason)?;
            let reason: &JObject = reason.as_ref();
            env.call_static_method(
                class,
                jni_str!("cranposeDeviceAuthAuthenticate"),
                jni_sig!("(Landroid/app/Activity;JLjava/lang/String;)V"),
                &[
                    JValue::Object(activity),
                    // The id travels as a Java long and comes back unchanged.
                    JValue::Long(request.id().cast_signed()),
                    JValue::Object(reason),
                ],
            )
            .and_then(jni::JValueOwned::v)
        });
        if let Err(error) = shown {
            log::warn!("cranpose: the device unlock prompt did not open: {error}");
            finish_device_auth(request, DeviceAuthOutcome::Failed);
        }
    }
}

fn native_on_device_auth_result(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    request: jlong,
    kind: jint,
    code: jint,
) {
    finish_device_auth(
        DeviceAuthRequest::from_id(request.cast_unsigned()),
        outcome(kind, code),
    );
}
