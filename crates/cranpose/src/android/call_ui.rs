//! Native VoIP call UI on Android through `CranposeCallUi` (Telecom
//! `ConnectionService` + `Notification.CallStyle`), carried only when the
//! application's build script declares `Use::call_ui()`.

use std::sync::Arc;

use cranpose_services::{
    CallMuteState, CallUiBackend, CallUiDescriptor, CallUiEndReason, CallUiError, CallUiMedia,
    publish_call_ui_event, set_platform_call_ui,
};
use jni::{
    EnvUnowned, jni_sig, jni_str,
    objects::{JClass, JObject, JValue},
    sys::{jboolean, jint, jlong},
};

use super::{
    call_ui_wire::{CallToggleFlag, decode_event, encode_end_reason},
    jni::{CachedClass, call_cranpose_class, natives},
};
use crate::capabilities::Backend;

static CALL_UI_CLASS: CachedClass = CachedClass::with_natives(
    "dev/cranpose/android/CranposeCallUi",
    natives! {
        fn native_on_call_ui_event(call_id: jlong, event_kind: jint, flag: jboolean);
    },
);

#[doc(hidden)]
pub const CALL_UI: Backend = Backend::new(|host| {
    if let Some(app) = host.activity() {
        set_platform_call_ui(Some(Arc::new(AndroidCallUi { app })));
    }
});

struct AndroidCallUi {
    app: android_activity::AndroidApp,
}

impl AndroidCallUi {
    fn invoke_descriptor(
        &self,
        method: &jni::strings::JNIStr,
        call: &CallUiDescriptor,
    ) -> Result<(), CallUiError> {
        call_cranpose_class(&self.app, &CALL_UI_CLASS, |env, activity, class| {
            let name = env.new_string(&call.display_name)?;
            let handle = env.new_string(&call.handle)?;
            let name_obj: &JObject = name.as_ref();
            let handle_obj: &JObject = handle.as_ref();
            env.call_static_method(
                class,
                method,
                jni_sig!("(Landroid/app/Activity;JLjava/lang/String;Ljava/lang/String;Z)V"),
                &[
                    JValue::Object(activity),
                    JValue::Long(call.call_id.cast_signed()),
                    JValue::Object(name_obj),
                    JValue::Object(handle_obj),
                    JValue::Bool(call.media == CallUiMedia::Video),
                ],
            )
            .and_then(jni::JValueOwned::v)
        })
        .map_err(CallUiError::Failed)
    }
}

impl CallUiBackend for AndroidCallUi {
    fn report_incoming_call(&self, call: &CallUiDescriptor) -> Result<(), CallUiError> {
        self.invoke_descriptor(jni_str!("cranposeCallUiReportIncoming"), call)
    }

    fn report_outgoing_call(&self, call: &CallUiDescriptor) -> Result<(), CallUiError> {
        self.invoke_descriptor(jni_str!("cranposeCallUiReportOutgoing"), call)
    }

    fn report_call_connected(&self, call_id: u64) -> Result<(), CallUiError> {
        call_cranpose_class(&self.app, &CALL_UI_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeCallUiReportConnected"),
                jni_sig!("(Landroid/app/Activity;J)V"),
                &[
                    JValue::Object(activity),
                    JValue::Long(call_id.cast_signed()),
                ],
            )
            .and_then(jni::JValueOwned::v)
        })
        .map_err(CallUiError::Failed)
    }

    fn report_call_ended(&self, call_id: u64, reason: CallUiEndReason) -> Result<(), CallUiError> {
        let code = encode_end_reason(reason);
        call_cranpose_class(&self.app, &CALL_UI_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeCallUiReportEnded"),
                jni_sig!("(Landroid/app/Activity;JI)V"),
                &[
                    JValue::Object(activity),
                    JValue::Long(call_id.cast_signed()),
                    JValue::Int(code),
                ],
            )
            .and_then(jni::JValueOwned::v)
        })
        .map_err(CallUiError::Failed)
    }

    fn set_call_muted(&self, call_id: u64, state: CallMuteState) -> Result<(), CallUiError> {
        call_cranpose_class(&self.app, &CALL_UI_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeCallUiSetMuted"),
                jni_sig!("(Landroid/app/Activity;JZ)V"),
                &[
                    JValue::Object(activity),
                    JValue::Long(call_id.cast_signed()),
                    JValue::Bool(state.is_muted()),
                ],
            )
            .and_then(jni::JValueOwned::v)
        })
        .map_err(CallUiError::Failed)
    }
}

fn native_on_call_ui_event<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    call_id: jlong,
    event_kind: jint,
    flag: jboolean,
) {
    if let Some(event) = decode_event(
        call_id.cast_unsigned(),
        event_kind,
        CallToggleFlag::from_jni(flag),
    ) {
        publish_call_ui_event(event);
        super::services::wake_native_loop();
    }
}
