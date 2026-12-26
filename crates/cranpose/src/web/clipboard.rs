use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::Arc,
};

use cranpose_app_shell::AppShell;
use cranpose_services::{
    ClipboardBackend, ClipboardCapabilities, ClipboardData, ClipboardError, ClipboardWriteData,
    IncomingContent, publish_clipboard_paste, set_platform_clipboard_service,
};
use cranpose_ui::clipboard_session::PlatformClipboard;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};

use super::renderer::WebRenderer;

const WEB_MEDIA_MIMES: &[(&str, &str)] = &[
    ("image/png", "pasted.png"),
    ("image/gif", "pasted.gif"),
    ("image/jpeg", "pasted.jpg"),
    ("image/webp", "pasted.webp"),
    ("application/pdf", "pasted.pdf"),
];

pub(crate) fn register_service() {
    set_platform_clipboard_service(Arc::new(WebRichClipboard));
}

pub(crate) fn install(app: &Rc<RefCell<AppShell<WebRenderer>>>, request_frame: Rc<dyn Fn()>) {
    register_service();
    let clipboard = Rc::new(WebClipboard {
        app: Rc::downgrade(app),
        request_frame,
    });
    app.borrow().app_context().enter(move || {
        cranpose_ui::clipboard_session::set_platform_clipboard(clipboard);
    });
}

fn dom_clipboard() -> Option<web_sys::Clipboard> {
    let clipboard = web_sys::window()?.navigator().clipboard();
    (!JsValue::from(clipboard.clone()).is_undefined()).then_some(clipboard)
}

fn wake_web_frame() {
    crate::thread_state::with(|state| {
        if let Some(wake) = state.web.host_surface_wake.borrow().as_ref() {
            wake();
        }
    });
}

struct WebRichClipboard;

impl ClipboardBackend for WebRichClipboard {
    fn capabilities(&self) -> ClipboardCapabilities {
        let available = dom_clipboard().is_some();
        ClipboardCapabilities {
            can_read_sync: false,
            can_read_files: true,
            can_read_images: true,
            can_read_html: true,
            can_write_rich: available,
            emits_paste_events: true,
        }
    }

    fn write(&self, data: &ClipboardWriteData) -> Result<(), ClipboardError> {
        let Some(clipboard) = dom_clipboard() else {
            return Err(ClipboardError::Unsupported);
        };
        if let Some(html) = &data.html {
            let html = html.clone();
            let fallback = data.text.clone();
            spawn_local(async move {
                write_html_async(&clipboard, &html, fallback.as_deref()).await;
            });
            return Ok(());
        }
        if let Some(text) = &data.text {
            let promise = clipboard.write_text(text);
            spawn_local(async move {
                if let Err(error) = JsFuture::from(promise).await {
                    log::warn!("browser clipboard write failed: {error:?}");
                }
            });
            return Ok(());
        }
        Err(ClipboardError::Unsupported)
    }

    fn request_paste(&self) -> Result<(), ClipboardError> {
        let Some(clipboard) = dom_clipboard() else {
            return Err(ClipboardError::Unsupported);
        };
        spawn_local(async move {
            if let Some(payload) = read_rich_async(&clipboard).await
                && !payload.is_empty()
            {
                publish_clipboard_paste(payload);
                wake_web_frame();
            }
        });
        Ok(())
    }
}

async fn write_html_async(clipboard: &web_sys::Clipboard, html: &str, fallback: Option<&str>) {
    if try_write_html_item(clipboard, html, fallback).await {
        return;
    }
    let text = fallback.unwrap_or(html);
    if let Err(error) = JsFuture::from(clipboard.write_text(text)).await {
        log::warn!("browser clipboard fallback text write failed: {error:?}");
    }
}

async fn try_write_html_item(
    clipboard: &web_sys::Clipboard,
    html: &str,
    fallback: Option<&str>,
) -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let Ok(ctor) = js_sys::Reflect::get(window.as_ref(), &JsValue::from_str("ClipboardItem"))
    else {
        return false;
    };
    let Ok(ctor) = ctor.dyn_into::<js_sys::Function>() else {
        return false;
    };
    let Ok(write_fn) = js_sys::Reflect::get(clipboard.as_ref(), &JsValue::from_str("write")) else {
        return false;
    };
    let Ok(write_fn) = write_fn.dyn_into::<js_sys::Function>() else {
        return false;
    };

    let map = js_sys::Object::new();
    let Some(html_blob) = make_text_blob(html, "text/html") else {
        return false;
    };
    let _ = js_sys::Reflect::set(&map, &JsValue::from_str("text/html"), &html_blob);
    if let Some(alt) = fallback
        && !alt.is_empty()
        && let Some(text_blob) = make_text_blob(alt, "text/plain")
    {
        let _ = js_sys::Reflect::set(&map, &JsValue::from_str("text/plain"), &text_blob);
    }
    let ctor_args = js_sys::Array::of1(&map);
    let Ok(item) = js_sys::Reflect::construct(&ctor, &ctor_args) else {
        return false;
    };
    let items = js_sys::Array::of1(&item);
    let Ok(promise) = write_fn.call1(clipboard.as_ref(), &items) else {
        return false;
    };
    let Ok(promise) = promise.dyn_into::<js_sys::Promise>() else {
        return false;
    };
    JsFuture::from(promise).await.is_ok()
}

fn make_text_blob(content: &str, mime: &str) -> Option<web_sys::Blob> {
    let parts = js_sys::Array::of1(&JsValue::from_str(content));
    let bag = web_sys::BlobPropertyBag::new();
    bag.set_type(mime);
    web_sys::Blob::new_with_str_sequence_and_options(&parts, &bag).ok()
}

async fn read_rich_async(clipboard: &web_sys::Clipboard) -> Option<ClipboardData> {
    if let Some(data) = try_read_clipboard_items(clipboard).await
        && !data.is_empty()
    {
        return Some(data);
    }
    let text = JsFuture::from(clipboard.read_text())
        .await
        .ok()
        .and_then(|value| value.as_string())
        .filter(|value| !value.is_empty())?;
    Some(ClipboardData::from_text(text))
}

async fn try_read_clipboard_items(clipboard: &web_sys::Clipboard) -> Option<ClipboardData> {
    let read_fn = js_sys::Reflect::get(clipboard.as_ref(), &JsValue::from_str("read"))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    let promise = read_fn
        .call0(clipboard.as_ref())
        .ok()?
        .dyn_into::<js_sys::Promise>()
        .ok()?;
    let value = JsFuture::from(promise).await.ok()?;
    let entries = js_sys::Array::from(&value);
    let mut payload = ClipboardData::default();
    for entry in entries.iter() {
        read_single_clipboard_item(&entry, &mut payload).await;
    }
    Some(payload)
}

async fn read_single_clipboard_item(entry: &JsValue, payload: &mut ClipboardData) {
    let Ok(types_val) = js_sys::Reflect::get(entry, &JsValue::from_str("types")) else {
        return;
    };
    let types: Vec<String> = js_sys::Array::from(&types_val)
        .iter()
        .filter_map(|v| v.as_string())
        .collect();

    for &(mime, name) in WEB_MEDIA_MIMES {
        if types.iter().any(|candidate| candidate == mime)
            && let Some(bytes) = read_item_blob_bytes(entry, mime).await
            && !bytes.is_empty()
        {
            payload.items.push(
                IncomingContent::from_bytes(bytes)
                    .with_name(name)
                    .with_mime_type(mime),
            );
            break;
        }
    }
    if payload.html.is_none()
        && types.iter().any(|candidate| candidate == "text/html")
        && let Some(html) = read_item_blob_text(entry, "text/html").await
    {
        payload.html = Some(html);
    }
    if payload.text.is_none()
        && types.iter().any(|candidate| candidate == "text/plain")
        && let Some(text) = read_item_blob_text(entry, "text/plain").await
    {
        payload.text = Some(text);
    }
}

async fn read_item_blob(entry: &JsValue, mime: &str) -> Option<web_sys::Blob> {
    let get_type = js_sys::Reflect::get(entry, &JsValue::from_str("getType"))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    let promise = get_type
        .call1(entry, &JsValue::from_str(mime))
        .ok()?
        .dyn_into::<js_sys::Promise>()
        .ok()?;
    JsFuture::from(promise)
        .await
        .ok()?
        .dyn_into::<web_sys::Blob>()
        .ok()
}

async fn read_item_blob_bytes(entry: &JsValue, mime: &str) -> Option<Vec<u8>> {
    let blob = read_item_blob(entry, mime).await?;
    let buffer = JsFuture::from(blob.array_buffer()).await.ok()?;
    Some(js_sys::Uint8Array::new(&buffer).to_vec())
}

async fn read_item_blob_text(entry: &JsValue, mime: &str) -> Option<String> {
    let blob = read_item_blob(entry, mime).await?;
    JsFuture::from(blob.text())
        .await
        .ok()?
        .as_string()
        .filter(|value| !value.is_empty())
}

struct WebClipboard {
    app: Weak<RefCell<AppShell<WebRenderer>>>,
    request_frame: Rc<dyn Fn()>,
}

impl PlatformClipboard for WebClipboard {
    fn write_text(&self, text: &str) {
        let Some(clipboard) = dom_clipboard() else {
            log::warn!("browser clipboard unavailable (insecure origin?); copy stayed in-page");
            return;
        };
        let promise = clipboard.write_text(text);
        spawn_local(async move {
            if let Err(error) = JsFuture::from(promise).await {
                log::warn!("browser clipboard write failed: {error:?}");
            }
        });
    }

    fn read_text(&self) -> Option<String> {
        None
    }

    fn can_request_paste(&self) -> bool {
        dom_clipboard().is_some()
    }

    fn request_paste(&self) -> bool {
        let Some(clipboard) = dom_clipboard() else {
            return false;
        };
        let promise = clipboard.read_text();
        let app = Weak::clone(&self.app);
        let request_frame = Rc::clone(&self.request_frame);
        spawn_local(async move {
            let text = match JsFuture::from(promise).await {
                Ok(value) => value.as_string().unwrap_or_default(),
                Err(error) => {
                    log::info!("browser clipboard read declined: {error:?}");
                    return;
                }
            };
            if text.is_empty() {
                return;
            }
            let Some(shell) = app.upgrade() else {
                return;
            };
            let pasted = match shell.try_borrow_mut() {
                Ok(mut shell) => {
                    shell.on_paste(&text);
                    true
                }
                Err(_) => false,
            };
            if pasted {
                request_frame();
            }
        });
        true
    }
}
