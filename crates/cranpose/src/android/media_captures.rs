//! Read-only access to device screenshots and videos on Android, through
//! `CranposeMediaCaptures`, which an application carries only when its build
//! script declares `Use::media_captures(...)`.

use std::sync::Arc;

use cranpose_services::{
    MediaCaptureEntry, MediaCaptureError, MediaCaptureKind, MediaCapturePermission, MediaCaptures,
    set_platform_media_captures,
};
use jni::{
    jni_sig, jni_str,
    objects::{JByteArray, JObject, JString, JValue},
};

use super::jni::{CachedClass, call_cranpose_activity_method, call_cranpose_class};
use crate::capabilities::Backend;

static MEDIA_CAPTURES_CLASS: CachedClass =
    CachedClass::new("dev/cranpose/android/CranposeMediaCaptures");

// Android runtime permissions routed to `publish_media_captures_permission`.
pub(crate) const MEDIA_CAPTURES_PERMISSIONS: [&str; 3] = [
    "android.permission.READ_MEDIA_IMAGES",
    "android.permission.READ_MEDIA_VIDEO",
    "android.permission.READ_EXTERNAL_STORAGE",
];

#[doc(hidden)]
pub const MEDIA_CAPTURES: Backend = Backend::new(|host| {
    if let Some(app) = host.activity() {
        set_platform_media_captures(Arc::new(AndroidMediaCaptures { app }));
    }
});

struct AndroidMediaCaptures {
    app: android_activity::AndroidApp,
}

fn kind_code(kind: MediaCaptureKind) -> i32 {
    match kind {
        MediaCaptureKind::Screenshot => 0,
        MediaCaptureKind::Video => 1,
    }
}

fn parse_entries(raw: &str) -> Vec<MediaCaptureEntry> {
    raw.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(6, '\t');
            let id = parts.next()?.to_owned();
            let kind = match parts.next()? {
                "1" => MediaCaptureKind::Video,
                _ => MediaCaptureKind::Screenshot,
            };
            let name = parts.next()?.to_owned();
            let relative_path = parts.next()?.to_owned();
            let size_bytes = parts.next()?.parse::<u64>().ok()?;
            let modified_secs = parts.next()?.parse::<u64>().ok()?;
            Some(MediaCaptureEntry {
                id,
                kind,
                name,
                relative_path,
                size_bytes,
                modified_secs,
            })
        })
        .collect()
}

impl MediaCaptures for AndroidMediaCaptures {
    fn permission(&self) -> MediaCapturePermission {
        let answer =
            call_cranpose_class(&self.app, &MEDIA_CAPTURES_CLASS, |env, activity, class| {
                env.call_static_method(
                    class,
                    jni_str!("cranposeMediaCapturesPermission"),
                    jni_sig!("(Landroid/app/Activity;)I"),
                    &[JValue::Object(activity)],
                )
                .and_then(jni::JValueOwned::i)
            });
        match answer {
            Ok(1) => MediaCapturePermission::Granted,
            Ok(2) => MediaCapturePermission::Denied,
            Ok(3) => MediaCapturePermission::Blocked,
            Ok(_) => MediaCapturePermission::NotAsked,
            Err(error) => {
                log::warn!("cranpose: media capture permission could not be read: {error}");
                MediaCapturePermission::NotAsked
            }
        }
    }

    fn request_permission(&self) {
        if let Err(error) = call_cranpose_activity_method(
            &self.app,
            &MEDIA_CAPTURES_CLASS,
            jni_str!("cranposeMediaCapturesRequestPermission"),
        ) {
            log::warn!("cranpose: media capture permission was not requested: {error}");
        }
    }

    fn open_settings(&self) {
        if let Err(error) = call_cranpose_activity_method(
            &self.app,
            &MEDIA_CAPTURES_CLASS,
            jni_str!("cranposeMediaCapturesOpenSettings"),
        ) {
            log::warn!("cranpose: media capture settings did not open: {error}");
        }
    }

    fn list_since(&self, since_secs: u64) -> Result<Vec<MediaCaptureEntry>, MediaCaptureError> {
        if self.permission() != MediaCapturePermission::Granted {
            return Err(MediaCaptureError::PermissionDenied);
        }
        let raw = call_cranpose_class(&self.app, &MEDIA_CAPTURES_CLASS, |env, activity, class| {
            let value = env
                .call_static_method(
                    class,
                    jni_str!("cranposeListMediaCaptures"),
                    jni_sig!("(Landroid/content/Context;J)Ljava/lang/String;"),
                    &[
                        JValue::Object(activity),
                        JValue::Long(i64::try_from(since_secs).unwrap_or(i64::MAX)),
                    ],
                )
                .and_then(jni::JValueOwned::l)?;
            if value.is_null() {
                return Ok(String::new());
            }
            let text = JString::cast_local(env, value)?;
            text.try_to_string(env)
        })
        .map_err(MediaCaptureError::Io)?;
        Ok(parse_entries(&raw))
    }

    fn read_chunk(
        &self,
        id: &str,
        kind: MediaCaptureKind,
        offset: u64,
        max_bytes: usize,
    ) -> Result<Vec<u8>, MediaCaptureError> {
        if self.permission() != MediaCapturePermission::Granted {
            return Err(MediaCaptureError::PermissionDenied);
        }
        let max_len = i32::try_from(max_bytes).unwrap_or(i32::MAX);
        let chunk =
            call_cranpose_class(&self.app, &MEDIA_CAPTURES_CLASS, |env, activity, class| {
                let id_str = env.new_string(id)?;
                let id_obj: &JObject = id_str.as_ref();
                let value = env
                    .call_static_method(
                        class,
                        jni_str!("cranposeReadMediaCaptureChunk"),
                        jni_sig!("(Landroid/content/Context;Ljava/lang/String;IJI)[B"),
                        &[
                            JValue::Object(activity),
                            JValue::Object(id_obj),
                            JValue::Int(kind_code(kind)),
                            JValue::Long(i64::try_from(offset).unwrap_or(i64::MAX)),
                            JValue::Int(max_len),
                        ],
                    )
                    .and_then(jni::JValueOwned::l)?;
                if value.is_null() {
                    return Ok(None);
                }
                let bytes = JByteArray::cast_local(env, value)?;
                Ok(Some(env.convert_byte_array(&bytes)?))
            })
            .map_err(MediaCaptureError::Io)?;
        chunk.ok_or(MediaCaptureError::NotFound)
    }
}
