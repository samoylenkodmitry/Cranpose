//! Android launcher icon switching via `CranposeAppIcon` (`<activity-alias>` + `PackageManager`).

use std::sync::Arc;

use cranpose_services::{AppIconBackend, AppIconError, AppIconOutcome, set_platform_app_icon};
use jni::{
    jni_sig, jni_str,
    objects::{JString, JValue},
};

use super::{
    app_icon_wire::{decode_active_icon, decode_icon_list, decode_set_result},
    jni::{CachedClass, call_cranpose_class},
};

static APP_ICON_CLASS: CachedClass = CachedClass::new("dev/cranpose/android/CranposeAppIcon");

struct AndroidAppIcon {
    app: android_activity::AndroidApp,
}

impl AppIconBackend for AndroidAppIcon {
    fn supports_app_icon(&self) -> bool {
        !self.available_icons().is_empty()
    }

    fn active_icon(&self) -> Option<String> {
        let raw = call_cranpose_class(&self.app, &APP_ICON_CLASS, |env, activity, class| {
            let value = env
                .call_static_method(
                    class,
                    jni_str!("cranposeActiveAppIcon"),
                    jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                    &[JValue::Object(activity)],
                )
                .and_then(jni::JValueOwned::l)?;
            JString::cast_local(env, value)?.try_to_string(env)
        });
        match raw {
            Ok(text) => decode_active_icon(&text),
            Err(_) => None,
        }
    }

    fn available_icons(&self) -> Vec<String> {
        let raw = call_cranpose_class(&self.app, &APP_ICON_CLASS, |env, activity, class| {
            let value = env
                .call_static_method(
                    class,
                    jni_str!("cranposeAvailableAppIcons"),
                    jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                    &[JValue::Object(activity)],
                )
                .and_then(jni::JValueOwned::l)?;
            JString::cast_local(env, value)?.try_to_string(env)
        });
        match raw {
            Ok(text) => decode_icon_list(&text),
            Err(_) => Vec::new(),
        }
    }

    fn set_icon(&self, icon: Option<&str>) -> Result<AppIconOutcome, AppIconError> {
        let requested = icon.unwrap_or("");
        let code = call_cranpose_class(&self.app, &APP_ICON_CLASS, |env, activity, class| {
            let j_name = env.new_string(requested)?;
            env.call_static_method(
                class,
                jni_str!("cranposeSetAppIcon"),
                jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)I"),
                &[JValue::Object(activity), JValue::Object(&j_name)],
            )
            .and_then(jni::JValueOwned::i)
        });
        match code {
            Ok(status) => decode_set_result(status, icon),
            Err(error) => Err(AppIconError::Failed(error)),
        }
    }
}

pub(crate) fn register(app: android_activity::AndroidApp) {
    set_platform_app_icon(Arc::new(AndroidAppIcon { app }));
}
