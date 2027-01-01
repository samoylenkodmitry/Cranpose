//! Notifications on Android, through `CranposeNotifications`. They work from
//! the application context, so a process that the system started for a service
//! posts them too. Only the question for the permission needs an activity.

use std::sync::Arc;

use cranpose_services::{
    NotificationInput, NotificationResponse, NotificationSound, Notifier, NotifyRequest,
    notification_categories, publish_notification_response, set_platform_notifier,
};
use jni::{
    EnvUnowned, jni_sig, jni_str,
    objects::{JClass, JString, JValue},
};

use super::jni::{AndroidContext, CachedClass, map_jni_error, with_android_activity_env};

static NOTIFICATIONS_CLASS: CachedClass =
    CachedClass::new("dev/cranpose/android/CranposeNotifications");

pub(crate) fn install_process(context: &'static AndroidContext) {
    set_platform_notifier(Arc::new(AndroidNotifier {
        context,
        activity: None,
    }));
}

pub(crate) fn install_activity(app: android_activity::AndroidApp) {
    if let Some(context) = super::process::context() {
        set_platform_notifier(Arc::new(AndroidNotifier {
            context,
            activity: Some(app),
        }));
    }
}

struct AndroidNotifier {
    context: &'static AndroidContext,
    activity: Option<android_activity::AndroidApp>,
}

impl Notifier for AndroidNotifier {
    fn request_permission(&self) {
        let Some(app) = &self.activity else {
            log::warn!("the notification permission needs an activity to ask for it");
            return;
        };
        let asked = with_android_activity_env(app, |env, activity| {
            env.call_method(
                &activity,
                jni_str!("cranposeNotifyRequestPermission"),
                jni_sig!("()V"),
                &[],
            )
            .map(|_| ())
            .map_err(|error| map_jni_error(env, error))
        });
        if let Err(error) = asked {
            log::warn!("the notification permission was not asked for: {error}");
        }
    }

    fn allowed(&self) -> bool {
        self.context
            .call_class(&NOTIFICATIONS_CLASS, |env, context, class| {
                env.call_static_method(
                    class,
                    jni_str!("allowed"),
                    jni_sig!("(Landroid/content/Context;)Z"),
                    &[JValue::Object(context)],
                )?
                .z()
            })
            .unwrap_or_else(|error| {
                log::warn!("the notification permission is not known: {error}");
                false
            })
    }

    fn notify(&self, request: NotifyRequest) {
        let posted = self
            .context
            .call_class(&NOTIFICATIONS_CLASS, |env, context, class| {
                let tag = env.new_string(&request.id)?;
                let title = env.new_string(&request.title)?;
                let body = env.new_string(&request.body)?;
                let deeplink = env.new_string(request.deeplink.as_deref().unwrap_or(""))?;
                let options = env.new_string(options(&request))?;
                env.call_static_method(
                    class,
                    jni_str!("post"),
                    jni_sig!(
                        "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;ZLjava/lang/String;Ljava/lang/String;)V"
                    ),
                    &[
                        JValue::Object(context),
                        JValue::Object(tag.as_ref()),
                        JValue::Object(title.as_ref()),
                        JValue::Object(body.as_ref()),
                        JValue::Bool(request.ongoing),
                        JValue::Object(deeplink.as_ref()),
                        JValue::Object(options.as_ref()),
                    ],
                )
                .map(|_| ())
            });
        if let Err(error) = posted {
            log::warn!("the notification was not posted: {error}");
        }
    }

    fn cancel(&self, id: &str) {
        let cancelled = self
            .context
            .call_class(&NOTIFICATIONS_CLASS, |env, context, class| {
                let tag = env.new_string(id)?;
                env.call_static_method(
                    class,
                    jni_str!("cancel"),
                    jni_sig!("(Landroid/content/Context;Ljava/lang/String;)V"),
                    &[JValue::Object(context), JValue::Object(tag.as_ref())],
                )
                .map(|_| ())
            });
        if let Err(error) = cancelled {
            log::warn!("the notification was not removed: {error}");
        }
    }
}

fn options(request: &NotifyRequest) -> String {
    use serde_json::json;
    let categories = notification_categories();
    let group = request
        .category
        .as_ref()
        .and_then(|id| categories.as_ref()?.iter().find(|group| group.id == *id));
    let mut options = json!({});
    if let Some(group) = group {
        let actions: Vec<_> = group
            .actions
            .iter()
            .map(|action| {
                let mut option = json!({"id": action.id, "title": action.title});
                if let NotificationInput::Text { placeholder, .. } = &action.input {
                    option["placeholder"] = json!(placeholder);
                }
                option
            })
            .collect();
        options["actions"] = actions.into();
    }
    match &request.sound {
        NotificationSound::Default => {}
        NotificationSound::Silent => options["silent"] = json!(true),
        NotificationSound::Named(name) => options["sound"] = json!(name),
    }
    options.to_string()
}

#[expect(unsafe_code, reason = "Android invokes this JNI symbol by name")]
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
    use super::jni::decode_jni_string;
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
