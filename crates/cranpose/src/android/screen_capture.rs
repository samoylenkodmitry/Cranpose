//! Consent-gated screen and view capture on Android, through
//! `CranposeScreenCapture` and `CranposeScreenCaptureService`, which an
//! application carries only when its build script declares
//! `Use::screen_capture()`.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use cranpose_services::{
    FrameFormat, ScreenCapture, ScreenCaptureConfig, ScreenCaptureError, ScreenCaptureEvent,
    ScreenCaptureKind, ScreenCaptureState, ScreenFrame, publish_screen_capture_event,
    publish_screen_frame, set_platform_screen_capture,
};
use jni::{
    Env, EnvUnowned, Outcome, jni_sig, jni_str,
    objects::{JByteArray, JClass, JObject, JString, JValue},
    sys::{jint, jlong},
};

use super::jni::{CachedClass, call_cranpose_class, natives};
use crate::capabilities::Backend;

static SCREEN_CAPTURE_CLASS: CachedClass = CachedClass::with_natives(
    "dev/cranpose/android/CranposeScreenCapture",
    natives! {
        fn native_on_state(next_state: jint);
        fn native_on_screenshot_ready(path: JString);
        fn native_on_recording_ready(path: JString, started_at_ns: jlong, duration_ms: jlong);
        fn native_on_stream_frame(width: jint, height: jint, rgba: jbyte[], timestamp_ns: jlong);
        fn native_on_failed(kind: jint, reason: JString);
    },
);
static STREAM_SEQUENCE: AtomicU64 = AtomicU64::new(0);
const KIND_SCREENSHOT: jint = 0;
const KIND_VIDEO: jint = 1;
const KIND_STREAM: jint = 2;

#[doc(hidden)]
pub const SCREEN_CAPTURE: Backend = Backend::new(|host| {
    if let Some(app) = host.activity() {
        set_platform_screen_capture(Arc::new(AndroidScreenCapture { app }));
    }
});

struct AndroidScreenCapture {
    app: android_activity::AndroidApp,
}

fn decode_state(code: jint) -> ScreenCaptureState {
    match code {
        1 => ScreenCaptureState::RequestingPermission,
        2 => ScreenCaptureState::CapturingScreenshot,
        3 => ScreenCaptureState::Recording,
        4 => ScreenCaptureState::Finalizing,
        5 => ScreenCaptureState::Streaming,
        _ => ScreenCaptureState::Idle,
    }
}

fn decode_kind(code: jint) -> ScreenCaptureKind {
    match code {
        KIND_VIDEO => ScreenCaptureKind::Video,
        KIND_STREAM => ScreenCaptureKind::Stream,
        _ => ScreenCaptureKind::Screenshot,
    }
}

fn map_error(text: String) -> ScreenCaptureError {
    match text.as_str() {
        "busy" => ScreenCaptureError::Busy,
        "not_recording" => ScreenCaptureError::NotRecording,
        "not_streaming" => ScreenCaptureError::NotStreaming,
        _ => ScreenCaptureError::Failed(text),
    }
}

impl AndroidScreenCapture {
    fn invoke(
        &self,
        call: impl for<'local> FnOnce(
            &mut Env<'local>,
            &JObject<'local>,
            &JClass<'local>,
        ) -> jni::errors::Result<JObject<'local>>,
    ) -> Result<(), ScreenCaptureError> {
        let answer =
            call_cranpose_class(&self.app, &SCREEN_CAPTURE_CLASS, |env, activity, class| {
                let value = call(env, activity, class)?;
                if value.is_null() {
                    return Ok(None);
                }
                let err = JString::cast_local(env, value)?;
                Ok(Some(err.try_to_string(env)?))
            })
            .map_err(ScreenCaptureError::Failed)?;
        match answer {
            None => Ok(()),
            Some(reason) => Err(map_error(reason)),
        }
    }

    fn start(&self, kind: jint, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        self.invoke(|env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeStartScreenCapture"),
                jni_sig!("(Landroid/app/Activity;IIIII)Ljava/lang/String;"),
                &[
                    JValue::Object(activity),
                    JValue::Int(kind),
                    JValue::Int(config.width.cast_signed()),
                    JValue::Int(config.height.cast_signed()),
                    JValue::Int(config.fps.cast_signed()),
                    JValue::Int(config.bitrate_bps.cast_signed()),
                ],
            )
            .and_then(jni::JValueOwned::l)
        })
    }
}

impl ScreenCapture for AndroidScreenCapture {
    fn state(&self) -> ScreenCaptureState {
        let code =
            call_cranpose_class(&self.app, &SCREEN_CAPTURE_CLASS, |env, _activity, class| {
                env.call_static_method(
                    class,
                    jni_str!("cranposeScreenCaptureState"),
                    jni_sig!("()I"),
                    &[],
                )
                .and_then(jni::JValueOwned::i)
            });
        decode_state(code.unwrap_or(0))
    }

    fn take_screenshot(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        self.start(KIND_SCREENSHOT, config)
    }

    fn start_recording(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        self.start(KIND_VIDEO, config)
    }

    fn stop_recording(&self) -> Result<(), ScreenCaptureError> {
        self.invoke(|env, activity, class| {
            env.call_static_method(
                class,
                jni_str!("cranposeStopScreenCapture"),
                jni_sig!("(Landroid/content/Context;)Ljava/lang/String;"),
                &[JValue::Object(activity)],
            )
            .and_then(jni::JValueOwned::l)
        })
    }

    fn supports_stream(&self) -> bool {
        true
    }

    fn start_stream(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        self.start(KIND_STREAM, config)
    }

    fn stop_stream(&self) -> Result<(), ScreenCaptureError> {
        match self.stop_recording() {
            Err(ScreenCaptureError::NotRecording) => Err(ScreenCaptureError::NotStreaming),
            other => other,
        }
    }
}

fn native_on_state(_env: EnvUnowned<'_>, _class: JClass<'_>, next_state: jint) {
    publish_screen_capture_event(ScreenCaptureEvent::StateChanged(decode_state(next_state)));
    super::services::wake_native_loop();
}

fn native_on_screenshot_ready<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
) {
    let read = env.with_env(|env| path.try_to_string(env));
    let Outcome::Ok(path) = read.into_outcome() else {
        return;
    };
    publish_screen_capture_event(ScreenCaptureEvent::ScreenshotReady { path });
    super::services::wake_native_loop();
}

fn native_on_recording_ready<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
    started_at_ns: jlong,
    duration_ms: jlong,
) {
    let read = env.with_env(|env| path.try_to_string(env));
    let Outcome::Ok(path) = read.into_outcome() else {
        return;
    };
    publish_screen_capture_event(ScreenCaptureEvent::RecordingReady {
        path,
        started_at_ns: started_at_ns.max(0).cast_unsigned(),
        duration_ms: duration_ms.max(0).cast_unsigned(),
    });
    super::services::wake_native_loop();
}

fn native_on_stream_frame<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    width: jint,
    height: jint,
    rgba: JByteArray<'local>,
    timestamp_ns: jlong,
) {
    let read = env.with_env(|env| env.convert_byte_array(&rgba));
    let Outcome::Ok(bytes) = read.into_outcome() else {
        return;
    };
    let (Ok(w), Ok(h)) = (u32::try_from(width), u32::try_from(height)) else {
        return;
    };
    let seq = STREAM_SEQUENCE
        .fetch_add(1, Ordering::Relaxed)
        .saturating_add(1);
    if let Some(frame) = ScreenFrame::new(
        w,
        h,
        FrameFormat::Rgba8,
        seq,
        timestamp_ns.max(0).cast_unsigned(),
        bytes,
    ) {
        publish_screen_frame(frame);
        super::services::wake_native_loop();
    }
}

fn native_on_failed<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    kind: jint,
    reason: JString<'local>,
) {
    let read = env.with_env(|env| reason.try_to_string(env));
    let Outcome::Ok(reason) = read.into_outcome() else {
        return;
    };
    publish_screen_capture_event(ScreenCaptureEvent::Failed {
        kind: decode_kind(kind),
        reason,
    });
    super::services::wake_native_loop();
}
