use std::sync::Arc;

use cranpose_services::{
    ClipboardBackend, ClipboardCapabilities, ClipboardData, ClipboardError, ClipboardImage,
    ClipboardWriteData, set_platform_clipboard_service,
};
use jni::{
    jni_sig, jni_str,
    objects::{JObjectArray, JString, JValue},
};

use super::{
    accessibility::while_app_waits,
    jni::{clear_pending_android_jni_exception, with_android_activity_env},
};

pub(crate) fn register(app: android_activity::AndroidApp) {
    set_platform_clipboard_service(Arc::new(AndroidRichClipboard { app }));
}

struct AndroidRichClipboard {
    app: android_activity::AndroidApp,
}

impl ClipboardBackend for AndroidRichClipboard {
    fn capabilities(&self) -> ClipboardCapabilities {
        ClipboardCapabilities::full_sync()
    }

    fn read(&self) -> Result<ClipboardData, ClipboardError> {
        let (text, html, encoded_uris) = read_android_clip(&self.app)?;
        let (items, uris) = super::drag_and_drop::parse_encoded_clip_uris(&encoded_uris);
        let data = ClipboardData {
            items,
            text: (!text.is_empty()).then_some(text),
            html: (!html.is_empty()).then_some(html),
            uris,
        };
        if data.is_empty() {
            Err(ClipboardError::Empty)
        } else {
            Ok(data)
        }
    }

    fn write(&self, data: &ClipboardWriteData) -> Result<(), ClipboardError> {
        if let Some(first_file) = data.files.first() {
            let path = first_file
                .to_str()
                .ok_or_else(|| ClipboardError::Failed("non-UTF-8 file path".to_owned()))?;
            return write_android_rich(&self.app, "", "", path);
        }
        if let Some(image) = &data.image {
            return write_android_rgba(&self.app, image);
        }
        if let Some(html) = &data.html {
            return write_android_rich(&self.app, data.text.as_deref().unwrap_or(""), html, "");
        }
        if let Some(text) = &data.text {
            return write_android_rich(&self.app, text, "", "");
        }
        Err(ClipboardError::Empty)
    }
}

fn read_android_clip(
    app: &android_activity::AndroidApp,
) -> Result<(String, String, String), ClipboardError> {
    with_android_activity_env(app, |env, activity| {
        let obj = while_app_waits(|| {
            env.call_method(
                &activity,
                jni_str!("cranposeClipboardGetRich"),
                jni_sig!("()[Ljava/lang/String;"),
                &[],
            )
        })
        .and_then(jni::JValueOwned::l)
        .map_err(|error| {
            clear_pending_android_jni_exception(env);
            error.to_string()
        })?;
        let array = env
            .cast_local::<JObjectArray<JString>>(obj)
            .map_err(|error| error.to_string())?;
        let text = decode_array_string(env, &array, 0)?;
        let html = decode_array_string(env, &array, 1)?;
        let uris = decode_array_string(env, &array, 2)?;
        Ok((text, html, uris))
    })
    .map_err(ClipboardError::Failed)
}

fn decode_array_string(
    env: &mut jni::Env<'_>,
    array: &JObjectArray<'_, JString<'_>>,
    index: usize,
) -> Result<String, String> {
    let elem = array
        .get_element(env, index)
        .map_err(|error| error.to_string())?;
    if elem.is_null() {
        return Ok(String::new());
    }
    elem.try_to_string(env).map_err(|error| error.to_string())
}

fn write_android_rich(
    app: &android_activity::AndroidApp,
    text: &str,
    html: &str,
    file_path: &str,
) -> Result<(), ClipboardError> {
    call_android_clipboard_write(
        app,
        "Android clipboard write returned false",
        |env, activity| {
            let text_j = env.new_string(text)?;
            let html_j = env.new_string(html)?;
            let path_j = env.new_string(file_path)?;
            env.call_method(
                activity,
                jni_str!("cranposeClipboardSetRich"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Z"),
                &[
                    JValue::Object(text_j.as_ref()),
                    JValue::Object(html_j.as_ref()),
                    JValue::Object(path_j.as_ref()),
                ],
            )
        },
    )
}

fn write_android_rgba(
    app: &android_activity::AndroidApp,
    image: &ClipboardImage,
) -> Result<(), ClipboardError> {
    let width = i32::try_from(image.width)
        .map_err(|_| ClipboardError::Failed("image width overflow".to_owned()))?;
    let height = i32::try_from(image.height)
        .map_err(|_| ClipboardError::Failed("image height overflow".to_owned()))?;
    call_android_clipboard_write(
        app,
        "Android clipboard image write returned false",
        |env, activity| {
            let bytes_j = env.byte_array_from_slice(&image.rgba)?;
            env.call_method(
                activity,
                jni_str!("cranposeClipboardSetRgba"),
                jni_sig!("(II[B)Z"),
                &[
                    JValue::Int(width),
                    JValue::Int(height),
                    JValue::Object(bytes_j.as_ref()),
                ],
            )
        },
    )
}

fn call_android_clipboard_write(
    app: &android_activity::AndroidApp,
    false_msg: &str,
    invoke: impl for<'local> FnOnce(
        &mut jni::Env<'local>,
        &jni::objects::JObject<'local>,
    ) -> jni::errors::Result<jni::objects::JValueOwned<'local>>,
) -> Result<(), ClipboardError> {
    let written = with_android_activity_env(app, |env, activity| {
        invoke(env, &activity)
            .and_then(jni::JValueOwned::z)
            .map_err(|error| {
                clear_pending_android_jni_exception(env);
                error.to_string()
            })
    })
    .map_err(ClipboardError::Failed)?;
    if written {
        Ok(())
    } else {
        Err(ClipboardError::Failed(false_msg.to_owned()))
    }
}
