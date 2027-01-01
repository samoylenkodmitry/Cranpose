//! Android home-screen shortcut pinning via `CranposeHomeShortcut` (`ShortcutManager`).

use std::sync::Arc;

use cranpose_services::{
    HomeShortcutBackend, HomeShortcutError, HomeShortcutOutcome, HomeShortcutRequest,
    set_platform_home_shortcut,
};
use jni::{
    jni_sig, jni_str,
    objects::{JObject, JValue},
};

use super::{
    home_shortcut_wire::decode_pin_result,
    jni::{CachedClass, call_cranpose_class},
};

static HOME_SHORTCUT_CLASS: CachedClass =
    CachedClass::new("dev/cranpose/android/CranposeHomeShortcut");

struct AndroidHomeShortcut {
    app: android_activity::AndroidApp,
}

impl HomeShortcutBackend for AndroidHomeShortcut {
    fn supports_home_shortcut(&self) -> bool {
        call_cranpose_class(&self.app, &HOME_SHORTCUT_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeHomeShortcutSupported"),
                jni_sig!("(Landroid/app/Activity;)Z"),
                &[JValue::Object(activity)],
            )
            .and_then(jni::JValueOwned::z)
        })
        .unwrap_or(false)
    }

    fn pin_shortcut(
        &self,
        request: &HomeShortcutRequest,
    ) -> Result<HomeShortcutOutcome, HomeShortcutError> {
        let code = call_cranpose_class(&self.app, &HOME_SHORTCUT_CLASS, |env, activity, class| {
            let j_id = env.new_string(&request.id)?;
            let j_label = env.new_string(&request.label)?;
            let j_uri = env.new_string(&request.uri)?;
            let j_icon: JObject<'_> = match request.icon_png.as_deref() {
                Some(bytes) => env.byte_array_from_slice(bytes)?.into(),
                None => JObject::null(),
            };
            env.call_static_method(
                class,
                jni_str!("cranposePinHomeShortcut"),
                jni_sig!("(Landroid/app/Activity;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;[B)I"),
                &[
                    JValue::Object(activity),
                    JValue::Object(&j_id),
                    JValue::Object(&j_label),
                    JValue::Object(&j_uri),
                    JValue::Object(&j_icon),
                ],
            )
            .and_then(jni::JValueOwned::i)
        });
        match code {
            Ok(status) => decode_pin_result(status),
            Err(error) => Err(HomeShortcutError::Failed(error)),
        }
    }
}

pub(crate) fn register(app: android_activity::AndroidApp) {
    set_platform_home_shortcut(Arc::new(AndroidHomeShortcut { app }));
}
