//! Android media output routing via `CranposeMediaRoute` (`android.media.MediaRouter`).

use std::sync::Arc;

use cranpose_services::{
    MediaRouteBackend, MediaRouteError, MediaRouteState, set_platform_media_route,
};
use jni::{
    jni_sig, jni_str,
    objects::{JString, JValue},
};

use super::{
    jni::{CachedClass, call_cranpose_class},
    media_route_wire::{decode_route_result, decode_route_snapshot},
};

static MEDIA_ROUTE_CLASS: CachedClass = CachedClass::new("dev/cranpose/android/CranposeMediaRoute");

struct AndroidMediaRoute {
    app: android_activity::AndroidApp,
}

impl MediaRouteBackend for AndroidMediaRoute {
    fn supports_route_picker(&self) -> bool {
        true
    }

    fn current_state(&self) -> MediaRouteState {
        let raw = call_cranpose_class(&self.app, &MEDIA_ROUTE_CLASS, |env, activity, class| {
            let value = env
                .call_static_method(
                    class,
                    jni_str!("cranposeMediaRouteSnapshot"),
                    jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                    &[JValue::Object(activity)],
                )
                .and_then(jni::JValueOwned::l)?;
            JString::cast_local(env, value)?.try_to_string(env)
        });
        match raw {
            Ok(text) => decode_route_snapshot(&text),
            Err(_) => MediaRouteState {
                active: None,
                routes: Vec::new(),
                picker_supported: true,
            },
        }
    }

    fn show_route_picker(&self) -> Result<(), MediaRouteError> {
        let code = call_cranpose_class(&self.app, &MEDIA_ROUTE_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeShowMediaRoutePicker"),
                jni_sig!("(Landroid/app/Activity;)I"),
                &[JValue::Object(activity)],
            )
            .and_then(jni::JValueOwned::i)
        });
        match code {
            Ok(status) => decode_route_result(status, None),
            Err(error) => Err(MediaRouteError::Failed(error)),
        }
    }

    fn select_route(&self, route_id: &str) -> Result<(), MediaRouteError> {
        let code = call_cranpose_class(&self.app, &MEDIA_ROUTE_CLASS, |env, activity, class| {
            let j_id = env.new_string(route_id)?;
            env.call_static_method(
                class,
                jni_str!("cranposeSelectMediaRoute"),
                jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)I"),
                &[JValue::Object(activity), JValue::Object(&j_id)],
            )
            .and_then(jni::JValueOwned::i)
        });
        match code {
            Ok(status) => decode_route_result(status, Some(route_id)),
            Err(error) => Err(MediaRouteError::Failed(error)),
        }
    }
}

pub(crate) fn register(app: android_activity::AndroidApp) {
    set_platform_media_route(Arc::new(AndroidMediaRoute { app }));
}
