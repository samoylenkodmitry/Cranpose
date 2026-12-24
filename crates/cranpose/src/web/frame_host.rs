//! The window a web app's frames are asked of: the one that holds its canvas.
//!
//! A canvas can move to another window -- a Document Picture-in-Picture window
//! floats it -- and a frame asked of the page it left runs on that page's
//! schedule, which a browser pauses or slows while the page is hidden, as it is
//! while the person works in the floating window.

use wasm_bindgen::{JsCast, JsValue, prelude::Closure};
use web_sys::{HtmlCanvasElement, Window};

/// Makes `canvas` the one whose window frames are asked of.
pub(crate) fn follow(canvas: &HtmlCanvasElement) {
    crate::thread_state::with(|state| *state.web.frame_canvas.borrow_mut() = Some(canvas.clone()));
}

/// The canvas the app draws into, once there is one.
pub(crate) fn canvas() -> Option<HtmlCanvasElement> {
    crate::thread_state::with(|state| state.web.frame_canvas.borrow().clone())
}

/// The window the canvas is in now, or the page's before there is a canvas.
pub(crate) fn window() -> Option<Window> {
    canvas()
        .and_then(|canvas| canvas.owner_document())
        .and_then(|document| document.default_view())
        .or_else(web_sys::window)
}

/// Whether a frame already asked for will come to `current`: it was asked of
/// that window, and the window is still open. A frame asked of a window the
/// canvas has since left, or of a floating window since closed, never comes.
pub(crate) fn asked_of(current: &Window) -> bool {
    crate::thread_state::with(|state| {
        state
            .web
            .frame_asked_of
            .borrow()
            .as_ref()
            .is_some_and(|asked| {
                AsRef::<JsValue>::as_ref(asked) == AsRef::<JsValue>::as_ref(current)
                    && !asked.closed().unwrap_or(true)
            })
    })
}

/// Records the window the pending frame was asked of.
pub(crate) fn note_asked(window: &Window) {
    crate::thread_state::with(|state| {
        *state.web.frame_asked_of.borrow_mut() = Some(window.clone());
    });
}

// Asks for the next frame: of the page's frame source when it set one, else of the window.
//
// A page sets `window.cranposeFrameSource` to an object with a `requestFrame(callback)`
// function to drive frames itself. A WebXR page sets it while an immersive session runs: the
// browser stops the window's frames then, and the session's frames follow the headset. A page
// that removes its source must call the callback it holds, or ask the window for it, so the
// app's next frame still comes.
pub(crate) fn request_frame(window: &Window, f: &Closure<dyn FnMut()>) -> bool {
    if let Some((source, request)) = page_frame_source(window) {
        return match request.call1(&source, f.as_ref()) {
            Ok(_) => true,
            Err(error) => {
                log::error!("cranposeFrameSource.requestFrame failed: {error:?}");
                false
            }
        };
    }
    match window.request_animation_frame(f.as_ref().unchecked_ref()) {
        Ok(_) => true,
        Err(error) => {
            log::error!("requestAnimationFrame registration failed: {error:?}");
            false
        }
    }
}

fn page_frame_source(window: &Window) -> Option<(JsValue, js_sys::Function)> {
    let source = js_sys::Reflect::get(window, &JsValue::from_str("cranposeFrameSource")).ok()?;
    if source.is_undefined() || source.is_null() {
        return None;
    }
    let request = js_sys::Reflect::get(&source, &JsValue::from_str("requestFrame")).ok()?;
    let request = request.dyn_into::<js_sys::Function>().ok()?;
    Some((source, request))
}
