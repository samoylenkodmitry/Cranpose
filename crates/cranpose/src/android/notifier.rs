//! Notifications on Android, through `CranposeNotifications`. They work from
//! the application context, so a process that the system started for a service
//! posts them too. Permission prompts and settings shortcuts require an activity.

use std::sync::Arc;

use cranpose_services::{
    NotificationInput, NotificationSound, Notifier, NotifyRequest, notification_categories,
    set_platform_notifier,
};
use jni::{jni_sig, jni_str, objects::JValue};

use super::jni::{
    AndroidContext, CachedClass, call_cranpose_class, map_jni_error, with_android_activity_env,
};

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
    fn sound_directory(&self) -> Option<std::path::PathBuf> {
        Some(super::host::internal_data_path()?.join("notification-sounds"))
    }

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

    fn supports_settings(&self) -> bool {
        self.activity.is_some()
    }

    fn open_settings(&self) -> bool {
        let Some(app) = &self.activity else {
            return false;
        };
        call_cranpose_class(app, &NOTIFICATIONS_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("openSettings"),
                jni_sig!("(Landroid/app/Activity;)Z"),
                &[JValue::Object(activity)],
            )?
            .z()
        })
        .unwrap_or_else(|error| {
            log::warn!("notification settings unavailable: {error}");
            false
        })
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
        NotificationSound::Installed(clip) => options["clip"] = json!(clip.file_name()),
    }
    options.to_string()
}
