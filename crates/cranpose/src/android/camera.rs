use std::sync::Arc;

use cranpose_services::{
    Camera, CameraError, CameraFrame, CameraLens, CameraLenses, CameraState, CameraStill,
    FlashMode, FrameFormat, LensFacing, publish_camera_frame, publish_camera_lenses,
    publish_camera_state, publish_camera_still, record_dropped_camera_frame, set_platform_camera,
};
use jni::{
    Env, EnvUnowned, JValueOwned, Outcome, jni_sig, jni_str,
    objects::{JByteArray, JClass, JString, JValue},
    signature::MethodSignature,
    strings::JNIStr,
    sys::{jint, jlong},
};

use super::jni::{CachedClass, call_cranpose_class, natives};
use crate::capabilities::Backend;

static CAMERA_CLASS: CachedClass = CachedClass::with_natives(
    "dev/cranpose/android/CranposeCamera",
    natives! {
        fn native_on_camera_frame(nv12: jbyte[], width: jint, height: jint, rotation_degrees: jint, sequence: jlong);
        fn native_on_camera_frame_dropped();
        fn native_on_camera_state(kind: jint, detail: JString);
        fn native_on_camera_still(jpeg: jbyte[], error: JString);
        fn native_on_camera_lenses(list: JString, active: JString);
    },
);

#[doc(hidden)]
pub const CAMERA: Backend = Backend::new(|host| {
    if let Some(app) = host.activity() {
        set_platform_camera(Arc::new(AndroidCamera { app }));
    }
});

struct AndroidCamera {
    app: android_activity::AndroidApp,
}

impl AndroidCamera {
    // Calls a camera method of the activity, which owns the session because
    // it owns the permission question.
    fn call<T>(
        &self,
        name: &'static JNIStr,
        signature: MethodSignature<'static, 'static>,
        argument: Option<JValue<'_>>,
        read: impl for<'local> FnOnce(&mut Env<'local>, JValueOwned<'local>) -> jni::errors::Result<T>,
    ) -> Result<T, String> {
        call_cranpose_class(&self.app, &CAMERA_CLASS, |env, activity, _| {
            let answer = env.call_method(activity, name, signature, argument.as_slice())?;
            read(env, answer)
        })
    }

    fn command(&self, name: &'static JNIStr) -> Result<(), String> {
        self.call(name, jni_sig!("()V"), None, |_, answer| answer.v())
    }

    fn text(&self, name: &'static JNIStr) -> Option<String> {
        self.call(
            name,
            jni_sig!("()Ljava/lang/String;"),
            None,
            |env, answer| JString::cast_local(env, answer.l()?)?.try_to_string(env),
        )
        .ok()
        .filter(|value| !value.is_empty())
    }
}

impl Camera for AndroidCamera {
    fn start(&self) -> Result<(), CameraError> {
        self.command(jni_str!("cranposeCameraStart"))
            .map_err(CameraError::Failed)
    }

    fn stop(&self) {
        let _ = self.command(jni_str!("cranposeCameraStop"));
    }

    fn request_still(&self) -> Result<(), CameraError> {
        self.command(jni_str!("cranposeCameraRequestStill"))
            .map_err(CameraError::Failed)
    }

    fn lenses(&self) -> Vec<CameraLens> {
        parse_lenses(
            &self
                .text(jni_str!("cranposeCameraLenses"))
                .unwrap_or_default(),
        )
    }

    fn lens(&self) -> Option<String> {
        self.text(jni_str!("cranposeCameraLens"))
    }

    fn use_lens(&self, id: &str) -> bool {
        call_cranpose_class(&self.app, &CAMERA_CLASS, |env, activity, _| {
            let id = env.new_string(id)?;
            env.call_method(
                activity,
                jni_str!("cranposeCameraUseLens"),
                jni_sig!("(Ljava/lang/String;)Z"),
                &[JValue::Object(id.as_ref())],
            )?
            .z()
        })
        .unwrap_or(false)
    }

    fn has_flash(&self) -> bool {
        self.call(
            jni_str!("cranposeCameraHasFlash"),
            jni_sig!("()Z"),
            None,
            |_, answer| answer.z(),
        )
        .unwrap_or(false)
    }

    fn set_flash(&self, mode: FlashMode) -> bool {
        let mode = match mode {
            FlashMode::Off => 0,
            FlashMode::Auto => 1,
            FlashMode::On => 2,
        };
        self.call(
            jni_str!("cranposeCameraSetFlash"),
            jni_sig!("(I)Z"),
            Some(JValue::Int(mode)),
            |_, answer| answer.z(),
        )
        .unwrap_or(false)
    }
}

fn parse_lenses(text: &str) -> Vec<CameraLens> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '|');
            let id = parts.next()?;
            let facing = parts.next()?;
            let name = parts.next()?;
            Some(CameraLens {
                id: id.to_string(),
                name: name.to_string(),
                facing: match facing {
                    "front" => LensFacing::Front,
                    "external" => LensFacing::External,
                    _ => LensFacing::Back,
                },
            })
        })
        .collect()
}

fn native_on_camera_frame<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    nv12: JByteArray<'local>,
    width: jint,
    height: jint,
    rotation_degrees: jint,
    sequence: jlong,
) {
    let decoded = env.with_env(|env| env.convert_byte_array(&nv12));
    let Outcome::Ok(bytes) = decoded.into_outcome() else {
        record_dropped_camera_frame();
        return;
    };
    let frame = CameraFrame::new(
        width.max(0) as u32,
        height.max(0) as u32,
        FrameFormat::Nv12,
        rotation_degrees.rem_euclid(360) as u16,
        sequence.max(0) as u64,
        bytes,
    );
    match frame {
        Some(frame) => publish_camera_frame(frame),
        None => record_dropped_camera_frame(),
    }
}

fn native_on_camera_frame_dropped(_env: EnvUnowned<'_>, _class: JClass<'_>) {
    record_dropped_camera_frame();
}

fn native_on_camera_state<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    kind: jint,
    detail: JString<'local>,
) {
    let decoded = env.with_env(|env| detail.try_to_string(env));
    let Outcome::Ok(detail) = decoded.into_outcome() else {
        return;
    };
    let state = match kind {
        1 => CameraState::Running {
            device: if detail.is_empty() {
                "Back camera".to_string()
            } else {
                detail
            },
        },
        2 => CameraState::Stopped,
        3 => CameraState::Failed(CameraError::Failed(if detail.is_empty() {
            "the camera session failed".to_string()
        } else {
            detail
        })),
        _ => CameraState::Idle,
    };
    publish_camera_state(state);
}

fn native_on_camera_still<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    jpeg: JByteArray<'local>,
    error: JString<'local>,
) {
    let decoded = env.with_env(|env| -> jni::errors::Result<(Option<Vec<u8>>, String)> {
        let bytes = if jpeg.is_null() {
            None
        } else {
            Some(env.convert_byte_array(&jpeg)?)
        };
        Ok((bytes, error.try_to_string(env)?))
    });
    let Outcome::Ok((bytes, error)) = decoded.into_outcome() else {
        return;
    };
    publish_camera_still(match bytes {
        Some(jpeg) if error.is_empty() => Ok(CameraStill { jpeg }),
        _ => Err(CameraError::Failed(if error.is_empty() {
            "the still capture produced no image".to_string()
        } else {
            error
        })),
    });
}

fn native_on_camera_lenses<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    list: JString<'local>,
    active: JString<'local>,
) {
    let decoded = env.with_env(|env| -> jni::errors::Result<(String, String)> {
        Ok((list.try_to_string(env)?, active.try_to_string(env)?))
    });
    let Outcome::Ok((list, active)) = decoded.into_outcome() else {
        return;
    };
    publish_camera_lenses(CameraLenses {
        lenses: parse_lenses(&list),
        active: (!active.is_empty()).then_some(active),
    });
}
