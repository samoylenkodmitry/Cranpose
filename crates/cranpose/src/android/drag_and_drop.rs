#![expect(
    unsafe_code,
    reason = "JNI calls between Android View.OnDragListener and Rust"
)]

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use cranpose_app_shell::AppShell;
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_services::{
    DragAndDropBackend, DragAndDropCapabilities, DragAndDropError, DragAndDropServiceEvent,
    DragDataKind, DragHover, DragOperation, DragPosition, DroppedData, IncomingContent,
    OutgoingDragData, OutgoingDragItem, publish_drag_and_drop_event, publish_incoming_content,
    set_platform_drag_and_drop,
};
use jni::{
    EnvUnowned, Outcome, jni_sig, jni_str,
    objects::{JClass, JString, JValue},
    sys::{jboolean, jfloat, jint},
};

use super::{
    jni::{clear_pending_android_jni_exception, with_android_activity_env},
    services::wake_native_loop,
};

const HOVER_ENTERED: i32 = 0;
const HOVER_MOVED: i32 = 1;
const HOVER_EXITED: i32 = 2;

const KIND_FILES: i32 = 1 << 0;
const KIND_PLAIN_TEXT: i32 = 1 << 1;
const KIND_HTML: i32 = 1 << 2;
const KIND_URI: i32 = 1 << 3;
const KIND_IMAGE: i32 = 1 << 4;

static DENSITY_BITS: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());

struct AndroidDragAndDrop {
    app: android_activity::AndroidApp,
}

impl DragAndDropBackend for AndroidDragAndDrop {
    fn capabilities(&self) -> DragAndDropCapabilities {
        DragAndDropCapabilities {
            can_receive_drop: true,
            can_start_drag: true,
            reports_hover_position: true,
        }
    }

    fn start_drag(&self, data: OutgoingDragData) -> Result<(), DragAndDropError> {
        let Some((text, html, uri)) = extract_outgoing_fields(data) else {
            return Err(DragAndDropError::Unsupported);
        };
        let started = call_android_start_drag(&self.app, &text, &html, &uri)?;
        if started {
            Ok(())
        } else {
            Err(DragAndDropError::Failed(
                "Android View.startDragAndDrop returned false".to_owned(),
            ))
        }
    }
}

fn extract_outgoing_fields(data: OutgoingDragData) -> Option<(String, String, String)> {
    let mut text = String::new();
    let mut html = String::new();
    let mut uri = String::new();
    for item in data.items {
        match item {
            OutgoingDragItem::PlainText(value) if text.is_empty() => text = value,
            OutgoingDragItem::Html(value) if html.is_empty() => html = value,
            OutgoingDragItem::FileUri(value) | OutgoingDragItem::Uri(value) if uri.is_empty() => {
                uri = value;
            }
            _ => {}
        }
    }
    (!text.is_empty() || !html.is_empty() || !uri.is_empty()).then_some((text, html, uri))
}

fn call_android_start_drag(
    app: &android_activity::AndroidApp,
    text: &str,
    html: &str,
    uri: &str,
) -> Result<bool, DragAndDropError> {
    with_android_activity_env(app, |env, activity| {
        let text_j = env.new_string(text).map_err(|e| e.to_string())?;
        let html_j = env.new_string(html).map_err(|e| e.to_string())?;
        let uri_j = env.new_string(uri).map_err(|e| e.to_string())?;
        env.call_method(
            &activity,
            jni_str!("cranposeStartDragAndDrop"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Z"),
            &[
                JValue::Object(text_j.as_ref()),
                JValue::Object(html_j.as_ref()),
                JValue::Object(uri_j.as_ref()),
            ],
        )
        .and_then(jni::JValueOwned::z)
        .map_err(|error| {
            clear_pending_android_jni_exception(env);
            error.to_string()
        })
    })
    .map_err(DragAndDropError::Failed)
}

pub(crate) fn register(app: android_activity::AndroidApp) {
    let density = super::event_loop::get_display_density(&app).max(f32::EPSILON);
    DENSITY_BITS.store(density.to_bits(), Ordering::Release);
    set_platform_drag_and_drop(Arc::new(AndroidDragAndDrop { app }));
}

pub(crate) fn drain_into_shell(
    app: &android_activity::AndroidApp,
    shell: &mut Option<AppShell<WgpuRenderer>>,
) {
    let density = super::event_loop::get_display_density(app).max(f32::EPSILON);
    DENSITY_BITS.store(density.to_bits(), Ordering::Release);
    if let Some(shell) = shell.as_mut() {
        crate::external_drag_queue::drain_into_shell(shell);
    }
}

pub(super) fn parse_encoded_clip_uris(encoded_uris: &str) -> (Vec<IncomingContent>, Vec<String>) {
    let mut items = Vec::new();
    let mut non_file_uris = Vec::new();
    for line in encoded_uris.lines() {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(3, '\t');
        let uri = parts.next().unwrap_or_default().trim();
        let name = parts.next().unwrap_or_default().trim();
        let mime = parts.next().unwrap_or_default().trim();
        if uri.is_empty() {
            continue;
        }
        if uri.starts_with("content://") || uri.starts_with("file://") {
            let mut content = IncomingContent::from_uri(uri);
            if !name.is_empty() {
                content = content.with_name(name);
            }
            if !mime.is_empty() {
                content = content.with_mime_type(mime);
            }
            items.push(content);
        } else {
            non_file_uris.push(uri.to_owned());
        }
    }
    (items, non_file_uris)
}

fn decode_kinds(mask: i32) -> Vec<DragDataKind> {
    let mut kinds = Vec::new();
    if mask & KIND_FILES != 0 {
        kinds.push(DragDataKind::Files);
    }
    if mask & KIND_PLAIN_TEXT != 0 {
        kinds.push(DragDataKind::PlainText);
    }
    if mask & KIND_HTML != 0 {
        kinds.push(DragDataKind::Html);
    }
    if mask & KIND_URI != 0 {
        kinds.push(DragDataKind::Uri);
    }
    if mask & KIND_IMAGE != 0 {
        kinds.push(DragDataKind::Image);
    }
    kinds
}

fn logical_position(x_px: f32, y_px: f32) -> DragPosition {
    let density = f32::from_bits(DENSITY_BITS.load(Ordering::Acquire)).max(f32::EPSILON);
    DragPosition::new(x_px / density, y_px / density)
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnDragHover(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    kind: jint,
    x_px: jfloat,
    y_px: jfloat,
    kind_mask: jint,
) {
    let event = match kind {
        // Android gives no coordinates with `ACTION_DRAG_ENTERED`: `getX` is 0.
        HOVER_ENTERED => DragAndDropServiceEvent::Entered(
            DragHover::new(decode_kinds(kind_mask)).with_operation(DragOperation::Copy),
        ),
        HOVER_MOVED => DragAndDropServiceEvent::Moved(
            DragHover::new(decode_kinds(kind_mask))
                .with_position(Some(logical_position(x_px, y_px)))
                .with_operation(DragOperation::Copy),
        ),
        HOVER_EXITED => DragAndDropServiceEvent::Exited,
        _ => return,
    };
    crate::external_drag_queue::push(event.clone());
    publish_drag_and_drop_event(event);
    wake_native_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnDrop<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    x_px: jfloat,
    y_px: jfloat,
    text: JString<'local>,
    html: JString<'local>,
    encoded_uris: JString<'local>,
) {
    let decoded = env.with_env(|env| -> jni::errors::Result<(String, String, String)> {
        Ok((
            text.try_to_string(env)?,
            html.try_to_string(env)?,
            encoded_uris.try_to_string(env)?,
        ))
    });
    let Outcome::Ok((text, html, encoded_uris)) = decoded.into_outcome() else {
        log::warn!("android drag-and-drop: drop payload strings failed to decode");
        return;
    };

    let (items, non_file_uris) = parse_encoded_clip_uris(&encoded_uris);
    for item in &items {
        publish_incoming_content(item.clone());
    }

    let dropped = DroppedData {
        position: Some(logical_position(x_px, y_px)),
        items,
        text: (!text.is_empty()).then_some(text),
        html: (!html.is_empty()).then_some(html),
        uris: non_file_uris,
        operation: DragOperation::Copy,
    };
    let event = if dropped.is_empty() {
        DragAndDropServiceEvent::Exited
    } else {
        DragAndDropServiceEvent::Dropped(dropped)
    };
    crate::external_drag_queue::push(event.clone());
    publish_drag_and_drop_event(event);
    wake_native_loop();
}

#[doc(hidden)]
#[unsafe(no_mangle)]
pub(crate) extern "system" fn Java_dev_cranpose_android_CranposeActivity_nativeOnOutgoingDragEnded(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    accepted: jboolean,
) {
    let op = if accepted {
        DragOperation::Copy
    } else {
        DragOperation::None
    };
    publish_drag_and_drop_event(DragAndDropServiceEvent::OutgoingFinished(op));
    wake_native_loop();
}
