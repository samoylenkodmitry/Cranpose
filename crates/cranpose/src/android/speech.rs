//! Native speech recognition on Android through `CranposeSpeech`
//! (`android.speech.SpeechRecognizer`), carried only when the application's
//! build script declares `Use::speech_recognition(...)`.

use std::sync::Arc;

use cranpose_services::{
    SpeechAvailability, SpeechBackend, SpeechError, SpeechRequest, publish_speech_event,
    set_platform_speech,
};
use jni::{
    EnvUnowned, Outcome, jni_sig, jni_str,
    objects::{JClass, JObject, JString, JValue},
    sys::jint,
};

use super::{
    jni::{CachedClass, call_cranpose_activity_method, call_cranpose_class, natives},
    speech_wire::{decode_availability, decode_event, decode_start_result, encode_on_device},
};
use crate::capabilities::Backend;

static SPEECH_CLASS: CachedClass = CachedClass::with_natives(
    "dev/cranpose/android/CranposeSpeech",
    natives! {
        fn native_on_speech_event(event_kind: jint, error_code: jint, text: JString);
    },
);

#[doc(hidden)]
pub const SPEECH_RECOGNITION: Backend = Backend::new(|host| {
    if let Some(app) = host.activity() {
        set_platform_speech(Some(Arc::new(AndroidSpeech { app })));
    }
});

struct AndroidSpeech {
    app: android_activity::AndroidApp,
}

impl SpeechBackend for AndroidSpeech {
    fn availability(&self) -> SpeechAvailability {
        let code = call_cranpose_class(&self.app, &SPEECH_CLASS, |env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeSpeechAvailability"),
                jni_sig!("(Landroid/app/Activity;)I"),
                &[JValue::Object(activity)],
            )
            .and_then(jni::JValueOwned::i)
        });
        match code {
            Ok(code) => decode_availability(code),
            Err(error) => {
                log::warn!("cranpose: speech availability could not be read: {error}");
                SpeechAvailability::Unsupported
            }
        }
    }

    fn start(&self, request: &SpeechRequest) -> Result<(), SpeechError> {
        let locale = request.locale.as_deref().unwrap_or("");
        let prompt = request.prompt.as_deref().unwrap_or("");
        let partial = request.partial_results.reports_partial();
        let on_device = encode_on_device(request.on_device);
        let code = call_cranpose_class(&self.app, &SPEECH_CLASS, |env, activity, class| {
            let locale_str = env.new_string(locale)?;
            let prompt_str = env.new_string(prompt)?;
            let locale_obj: &JObject = locale_str.as_ref();
            let prompt_obj: &JObject = prompt_str.as_ref();
            env.call_static_method(
                class,
                jni_str!("cranposeSpeechStart"),
                jni_sig!("(Landroid/app/Activity;Ljava/lang/String;ZILjava/lang/String;)I"),
                &[
                    JValue::Object(activity),
                    JValue::Object(locale_obj),
                    JValue::Bool(partial),
                    JValue::Int(on_device),
                    JValue::Object(prompt_obj),
                ],
            )
            .and_then(jni::JValueOwned::i)
        })
        .map_err(SpeechError::Failed)?;
        decode_start_result(code)
    }

    fn stop(&self) -> Result<(), SpeechError> {
        call_cranpose_activity_method(&self.app, &SPEECH_CLASS, jni_str!("cranposeSpeechStop"))
            .map_err(SpeechError::Failed)
    }

    fn cancel(&self) {
        if let Err(error) = call_cranpose_activity_method(
            &self.app,
            &SPEECH_CLASS,
            jni_str!("cranposeSpeechCancel"),
        ) {
            log::warn!("cranpose: speech recognition cancel failed: {error}");
        }
    }
}

fn read_jni_text<'local>(env: &mut EnvUnowned<'local>, text: JString<'local>) -> String {
    match env.with_env(|env| text.try_to_string(env)).into_outcome() {
        Outcome::Ok(s) => s,
        _ => String::new(),
    }
}

fn native_on_speech_event<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    event_kind: jint,
    error_code: jint,
    text: JString<'local>,
) {
    let payload = read_jni_text(&mut env, text);
    if let Some(event) = decode_event(event_kind, error_code, payload) {
        publish_speech_event(event);
        super::services::wake_native_loop();
    }
}
