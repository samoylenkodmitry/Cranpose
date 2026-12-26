use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_platform_web::WebPlatform;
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

fn handle_dom_paste(
    event: &web_sys::ClipboardEvent,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: &Rc<dyn Fn()>,
) {
    use cranpose_services::{
        ClipboardData, has_clipboard_paste_observers, publish_clipboard_paste,
    };

    let Some(data) = event.clipboard_data() else {
        return;
    };
    let files = super::drop::collect_transfer_files(&data);
    let text = super::drop::read_transfer_string(&data, "text/plain");
    let html = super::drop::read_transfer_string(&data, "text/html");
    let uris = super::drop::read_transfer_string(&data, "text/uri-list")
        .map_or_default(|raw| super::drop::parse_uri_list(&raw));

    if !files.is_empty() {
        event.prevent_default();
        let wake = Rc::clone(request_frame);
        wasm_bindgen_futures::spawn_local(async move {
            let mut items = Vec::with_capacity(files.len());
            for file in files {
                if let Some(content) = super::drop::read_dropped_file(file).await {
                    items.push(content);
                }
            }
            let payload = ClipboardData {
                items,
                text,
                html,
                uris,
            };
            if !payload.is_empty() {
                publish_clipboard_paste(payload);
                wake();
            }
        });
        return;
    }

    let rich_observers = has_clipboard_paste_observers();
    if rich_observers && (html.is_some() || !uris.is_empty()) {
        event.prevent_default();
        publish_clipboard_paste(ClipboardData {
            items: Vec::new(),
            text,
            html,
            uris,
        });
        request_frame();
        return;
    }

    if let Some(plain) = text
        && let Ok(mut app_mut) = app.try_borrow_mut()
    {
        if app_mut.on_paste(&plain) {
            event.prevent_default();
        } else if rich_observers {
            event.prevent_default();
            publish_clipboard_paste(ClipboardData::from_text(plain));
        }
        request_frame();
    }
}
