use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{Document, Element, HtmlCanvasElement, HtmlElement, Window};

use super::backend_preference::{NoWebGpu, ResolvedWebBackend, WebBackendPreference};

const OVERLAY_ATTR: &str = "data-cranpose-startup-error";

fn startup_copy(failure: &NoWebGpu) -> (&'static str, &'static [&'static str], String) {
    let gpu_line = if failure.navigator_gpu {
        "navigator.gpu: present (requestAdapter returned null)"
    } else {
        "navigator.gpu: unavailable"
    };
    let (webgpu_state, webgl2_state) = match failure.fallback {
        Some(ResolvedWebBackend::Gl) => (
            "WebGPU adapter: unavailable",
            "WebGL2 context: available (disabled by ?backend=webgpu)",
        ),
        Some(ResolvedWebBackend::WebGpu) => (
            "WebGPU adapter: available (disabled by ?backend=gl)",
            "WebGL2 context: unavailable",
        ),
        None => ("WebGPU adapter: unavailable", "WebGL2 context: unavailable"),
    };
    let technical = format!(
        "No graphics backend is available.\nbackend preference: {}\n{gpu_line}\n{webgpu_state}\n{webgl2_state}",
        failure.preference.query_name()
    );
    match (failure.preference, failure.fallback) {
        (WebBackendPreference::WebGpu, Some(ResolvedWebBackend::Gl)) => (
            "WebGPU is unavailable in this browser. Reload without the ?backend=webgpu override to use WebGL2.",
            &[
                "WebGPU is unavailable in this browser, though WebGL2 is available.",
                "Reload without ?backend=webgpu to let Cranpose start on WebGL2.",
            ],
            technical,
        ),
        (WebBackendPreference::Gl, Some(ResolvedWebBackend::WebGpu)) => (
            "WebGL2 is unavailable in this browser. Reload without the ?backend=gl override to use WebGPU.",
            &[
                "WebGL2 is unavailable in this browser, though WebGPU is available.",
                "Reload without ?backend=gl to let Cranpose start on WebGPU.",
            ],
            technical,
        ),
        _ => (
            "This browser has graphics acceleration turned off, so it offers neither WebGPU nor WebGL.",
            &[
                "This browser has graphics acceleration turned off, so it offers neither WebGPU nor WebGL.",
                "In Chrome or Edge, open Settings \u{2192} System, turn on \u{201c}Use graphics acceleration when available\u{201d}, and relaunch the browser. Open chrome://gpu to check that WebGPU or WebGL is enabled.",
                "In Firefox, turn on hardware acceleration in Settings \u{2192} General \u{2192} Performance. In Safari, turn off Lockdown Mode for this site or enable WebGL in Safari\u{2019}s settings.",
            ],
            technical,
        ),
    }
}

fn append_styled(
    document: &Document,
    parent: &Element,
    tag: &str,
    css: &str,
    text: Option<&str>,
) -> Option<Element> {
    let element = document.create_element(tag).ok()?;
    if !css.is_empty() {
        let _ = element.set_attribute("style", css);
    }
    if let Some(text) = text {
        element.set_text_content(Some(text));
    }
    let _ = parent.append_child(&element);
    Some(element)
}

fn append_reload_button(window: &Window, document: &Document, parent: &Element) {
    let Some(button) = append_styled(
        document,
        parent,
        "button",
        "margin:0.45rem 0 1rem;min-width:6.5rem;min-height:2.6rem;border:0;border-radius:0.8rem;\
         background:#27283a;color:#ffffff;font:inherit;font-size:0.9rem;font-weight:600;\
         cursor:pointer;",
        Some("Reload"),
    ) else {
        return;
    };
    let _ = button.set_attribute("type", "button");
    let reload_window = window.clone();
    let on_click = Closure::wrap(Box::new(move || {
        let _ = reload_window.location().reload();
    }) as Box<dyn FnMut()>);
    if let Some(html_button) = button.dyn_ref::<HtmlElement>() {
        let _ = html_button
            .add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref());
        on_click.forget();
    }
}

fn append_technical_details(document: &Document, parent: &Element, technical: &str) {
    let Some(details) = append_styled(
        document,
        parent,
        "details",
        "width:100%;text-align:left;color:#626577;font-size:0.78rem;",
        None,
    ) else {
        return;
    };
    let _ = append_styled(
        document,
        &details,
        "summary",
        "cursor:pointer;text-align:center;user-select:none;",
        Some("Technical details"),
    );
    let _ = append_styled(
        document,
        &details,
        "pre",
        "margin:0.5rem 0 0;padding:0.75rem;border-radius:0.65rem;background:#eceef5;\
         color:#2c2e3a;white-space:pre-wrap;overflow-wrap:anywhere;font-size:0.75rem;\
         line-height:1.45;",
        Some(technical),
    );
}

fn mount_overlay(
    window: &Window,
    document: &Document,
    canvas: &HtmlCanvasElement,
    paragraphs: &[&str],
    technical: &str,
) {
    let _ = canvas.set_attribute("aria-hidden", "true");
    if let Some(existing) = document
        .query_selector(&format!("[{OVERLAY_ATTR}]"))
        .ok()
        .flatten()
    {
        existing.remove();
    }
    let Some(body) = document.body() else {
        return;
    };
    let Some(overlay) = append_styled(
        document,
        body.as_ref(),
        "main",
        "position:fixed;inset:0;z-index:9999;display:grid;place-items:center;overflow:auto;\
         box-sizing:border-box;padding:24px;background:#f6f7fb;color:#171821;\
         font-family:Inter,ui-sans-serif,-apple-system,BlinkMacSystemFont,\"Segoe UI\",sans-serif;",
        None,
    ) else {
        return;
    };
    let _ = overlay.set_attribute(OVERLAY_ATTR, "true");
    let _ = overlay.set_attribute("role", "alert");

    let Some(card) = append_styled(
        document,
        &overlay,
        "div",
        "display:flex;flex-direction:column;align-items:center;width:min(28rem,100%);\
         text-align:center;",
        None,
    ) else {
        return;
    };
    let _ = append_styled(
        document,
        &card,
        "div",
        "display:grid;place-items:center;width:3.5rem;height:3.5rem;margin-bottom:1.1rem;\
         border:1px solid rgba(65,63,121,0.1);border-radius:1.25rem;background:#ffffff;\
         color:#bc3347;font-size:1.4rem;font-weight:750;",
        Some("!"),
    )
    .map(|badge| badge.set_attribute("aria-hidden", "true"));
    let _ = append_styled(
        document,
        &card,
        "h1",
        "margin:0 0 0.7rem;font-size:1.1rem;font-weight:650;letter-spacing:-0.01em;",
        Some("Cranpose couldn\u{2019}t start"),
    );
    for text in paragraphs {
        let _ = append_styled(
            document,
            &card,
            "p",
            "margin:0 0 0.65rem;max-width:100%;color:#4d5060;font-size:0.88rem;line-height:1.5;",
            Some(text),
        );
    }
    append_reload_button(window, document, &card);
    append_technical_details(document, &card, technical);
}

// Displays a readable page notice when neither WebGPU nor WebGL2 can run, and
// returns a structured JS error so host shells can record the error state
// without drawing a second alert.
pub(super) fn show_startup_error(
    window: &Window,
    document: &Document,
    canvas: &HtmlCanvasElement,
    failure: &NoWebGpu,
) -> JsValue {
    let (summary, paragraphs, technical) = startup_copy(failure);
    log::error!("{summary}\n{technical}");
    mount_overlay(window, document, canvas, paragraphs, &technical);
    let error = js_sys::Error::new(summary);
    let _ = js_sys::Reflect::set(
        &error,
        &JsValue::from_str("cranposeStartupError"),
        &JsValue::TRUE,
    );
    let _ = js_sys::Reflect::set(
        &error,
        &JsValue::from_str("technicalDetails"),
        &JsValue::from_str(&technical),
    );
    error.into()
}
