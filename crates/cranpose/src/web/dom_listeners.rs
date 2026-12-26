use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_platform_web::WebPlatform;
use cranpose_services::{ClipboardData, has_clipboard_paste_observers, publish_clipboard_paste};
use wasm_bindgen::{JsCast, prelude::*};
use web_sys::{HtmlCanvasElement, WheelEvent};

use super::renderer::WebRenderer;

fn wheel_uptime_millis() -> u64 {
    crate::thread_state::with(|state| {
        state
            .web
            .wheel_epoch
            .get_or_init(web_time::Instant::now)
            .elapsed()
            .as_millis() as u64
    })
}

#[inline(never)]
pub(crate) fn attach(
    document: &web_sys::Document,
    canvas: &HtmlCanvasElement,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    platform: &Rc<RefCell<WebPlatform>>,
    request_frame: &Rc<dyn Fn()>,
) -> Result<(), JsValue> {
    {
        let app = Rc::clone(app);
        let platform = Rc::clone(platform);
        let wheel_canvas = canvas.clone();
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: WheelEvent| {
            let (x, y) = super::pointer::canvas_position(&wheel_canvas, &event);
            let logical = platform.borrow().pointer_position(x, y);
            let wheel = super::wheel::wheel_scroll_from_dom(
                event.delta_x() as f32,
                event.delta_y() as f32,
                event.delta_mode(),
                super::wheel::WebWheelPage {
                    width: wheel_canvas.client_width() as f32,
                    height: wheel_canvas.client_height() as f32,
                },
                super::event_loop::web_modifiers(&event),
                wheel_uptime_millis(),
            );
            if let Ok(mut app_mut) = app.try_borrow_mut() {
                if app_mut.wheel_scrolled_at(logical.x, logical.y, wheel) {
                    event.prevent_default();
                }
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        canvas.add_event_listener_with_callback("wheel", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }

    super::pointer::listen(
        canvas,
        Rc::clone(app),
        Rc::clone(platform),
        Rc::clone(request_frame),
    )?;

    attach_keyboard_listeners(document, app, request_frame)?;
    attach_clipboard_listeners(document, app, request_frame)
}

fn attach_keyboard_listeners(
    document: &web_sys::Document,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: &Rc<dyn Fn()>,
) -> Result<(), JsValue> {
    {
        let app = Rc::clone(app);
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::KeyboardEvent| {
            use cranpose_app_shell::{KeyEvent, KeyEventType};
            let Some((key, modifiers)) = super::keys::web_key_event_prefix(&event) else {
                return;
            };
            let text = {
                let key = event.key();
                if key.len() == 1 { key } else { String::new() }
            };
            let key_event = KeyEvent::new(key, text, modifiers, KeyEventType::KeyDown)
                .with_repeat_count(u32::from(event.repeat()));
            if let Ok(mut app_mut) = app.try_borrow_mut() {
                if super::keys::key_down_taken(&mut app_mut, &key_event) {
                    event.prevent_default();
                }
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        document.add_event_listener_with_callback("keydown", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
    {
        let app = Rc::clone(app);
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::KeyboardEvent| {
            use cranpose_app_shell::{KeyEvent, KeyEventType};
            let Some((key, modifiers)) = super::keys::web_key_event_prefix(&event) else {
                return;
            };
            let key_event = KeyEvent::new(key, "", modifiers, KeyEventType::KeyUp);
            if let Ok(mut app_mut) = app.try_borrow_mut() {
                app_mut.on_key_event(&key_event);
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        document.add_event_listener_with_callback("keyup", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
    Ok(())
}

fn attach_clipboard_listeners(
    document: &web_sys::Document,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: &Rc<dyn Fn()>,
) -> Result<(), JsValue> {
    {
        let app = Rc::clone(app);
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::ClipboardEvent| {
            handle_dom_paste(&event, &app, &request_frame);
        }) as Box<dyn FnMut(_)>);
        document.add_event_listener_with_callback("paste", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
    {
        let app = Rc::clone(app);
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::ClipboardEvent| {
            if let Ok(mut app_mut) = app.try_borrow_mut()
                && let Some(text) = app_mut.on_copy()
            {
                if let Some(data) = event.clipboard_data() {
                    let _ = data.set_data("text/plain", &text);
                    event.prevent_default();
                }
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        document.add_event_listener_with_callback("copy", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
    {
        let app = Rc::clone(app);
        let request_frame = Rc::clone(request_frame);
        let closure = Closure::wrap(Box::new(move |event: web_sys::ClipboardEvent| {
            if let Ok(mut app_mut) = app.try_borrow_mut()
                && let Some(text) = app_mut.on_cut()
            {
                if let Some(data) = event.clipboard_data() {
                    let _ = data.set_data("text/plain", &text);
                    event.prevent_default();
                }
                request_frame();
            }
        }) as Box<dyn FnMut(_)>);
        document.add_event_listener_with_callback("cut", closure.as_ref().unchecked_ref())?;
        closure.forget();
    }
    Ok(())
}

// Copied text often comes with HTML and a picture of itself, as from a table. The
// focused field takes its text. A copied file comes with its name as plain text and
// without HTML: it goes to the app, where the app observes pastes.
fn handle_dom_paste(
    event: &web_sys::ClipboardEvent,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: &Rc<dyn Fn()>,
) {
    use super::drop::{collect_transfer_files, parse_uri_list, read_transfer_string};

    let Some(transfer) = event.clipboard_data() else {
        return;
    };
    let text = read_transfer_string(&transfer, "text/plain");
    let html = read_transfer_string(&transfer, "text/html");
    let observed = has_clipboard_paste_observers();
    let files = if observed {
        collect_transfer_files(&transfer)
    } else {
        Vec::new()
    };

    let copied_files = !files.is_empty() && html.is_none();
    if !copied_files
        && let Some(plain) = &text
        && let Ok(mut app) = app.try_borrow_mut()
        && app.on_paste(plain)
    {
        event.prevent_default();
        request_frame();
        return;
    }
    if !observed {
        return;
    }
    event.prevent_default();
    let mut data = ClipboardData {
        items: Vec::with_capacity(files.len()),
        text,
        html,
        uris: read_transfer_string(&transfer, "text/uri-list")
            .map_or_default(|raw| parse_uri_list(&raw)),
    };
    let request_frame = Rc::clone(request_frame);
    wasm_bindgen_futures::spawn_local(async move {
        for file in files {
            data.items
                .extend(super::drop::read_dropped_file(file).await);
        }
        publish_clipboard_paste(data);
        request_frame();
    });
}
