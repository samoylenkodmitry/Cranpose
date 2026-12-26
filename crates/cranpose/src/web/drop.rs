use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::AppShell;
use cranpose_services::{
    DragAndDropServiceEvent, DragDataKind, DragHover, DragOperation, DragPosition, DroppedData,
    IncomingContent, publish_drag_and_drop_event, publish_incoming_content,
};
use cranpose_ui::{DragAndDropPayload, Point};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{DataTransfer, DragEvent, File, HtmlCanvasElement};

use super::renderer::WebRenderer;

#[derive(Clone)]
struct DropContext {
    canvas: HtmlCanvasElement,
    depth: Rc<Cell<u32>>,
    app: Rc<RefCell<AppShell<WebRenderer>>>,
    wake: Rc<dyn Fn()>,
}

#[derive(Clone, Copy)]
enum HoverPhase {
    Entered,
    Moved,
}

impl DropContext {
    fn emit_hover(&self, event: &DragEvent, phase: HoverPhase) {
        let hover = build_hover(&self.canvas, event);
        let local = hover.position.map(to_ui_point);
        let service_event = match phase {
            HoverPhase::Entered => DragAndDropServiceEvent::Entered(hover.clone()),
            HoverPhase::Moved => DragAndDropServiceEvent::Moved(hover.clone()),
        };
        publish_drag_and_drop_event(service_event);
        self.app
            .borrow_mut()
            .primary()
            .external_drag_hover(Rc::new(hover), local);
        (self.wake)();
    }

    fn emit_exit(&self) {
        publish_drag_and_drop_event(DragAndDropServiceEvent::Exited);
        self.app.borrow_mut().primary().external_drag_exit();
        (self.wake)();
    }
}

fn add_drag_listener(
    canvas: &HtmlCanvasElement,
    event_name: &str,
    handler: impl FnMut(DragEvent) + 'static,
) -> Result<(), JsValue> {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(_)>);
    canvas.add_event_listener_with_callback(event_name, closure.as_ref().unchecked_ref())?;
    closure.forget();
    Ok(())
}

pub(crate) fn install(
    canvas: &HtmlCanvasElement,
    app: Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: Rc<dyn Fn()>,
) -> Result<(), JsValue> {
    let ctx = DropContext {
        canvas: canvas.clone(),
        depth: Rc::new(Cell::new(0)),
        app,
        wake: request_frame,
    };

    let enter_ctx = ctx.clone();
    add_drag_listener(canvas, "dragenter", move |event| {
        event.prevent_default();
        let prev = enter_ctx.depth.get();
        enter_ctx.depth.set(prev.saturating_add(1));
        let phase = if prev == 0 {
            HoverPhase::Entered
        } else {
            HoverPhase::Moved
        };
        enter_ctx.emit_hover(&event, phase);
    })?;

    let over_ctx = ctx.clone();
    add_drag_listener(canvas, "dragover", move |event| {
        event.prevent_default();
        if let Some(transfer) = event.data_transfer() {
            transfer.set_drop_effect("copy");
        }
        over_ctx.emit_hover(&event, HoverPhase::Moved);
    })?;

    let leave_ctx = ctx.clone();
    add_drag_listener(canvas, "dragleave", move |_event| {
        let next = leave_ctx.depth.get().saturating_sub(1);
        leave_ctx.depth.set(next);
        if next == 0 {
            leave_ctx.emit_exit();
        }
    })?;

    add_drag_listener(canvas, "drop", move |event| {
        event.prevent_default();
        ctx.depth.set(0);
        let position = canvas_drag_position(&ctx.canvas, &event);
        let Some(data_transfer) = event.data_transfer() else {
            ctx.emit_exit();
            return;
        };
        let pending = PendingWebDrop {
            position,
            files: collect_transfer_files(&data_transfer),
            text: read_transfer_string(&data_transfer, "text/plain"),
            html: read_transfer_string(&data_transfer, "text/html"),
            uris: read_transfer_string(&data_transfer, "text/uri-list")
                .map_or_default(|raw| parse_uri_list(&raw)),
        };
        let app = Rc::clone(&ctx.app);
        let wake = Rc::clone(&ctx.wake);
        spawn_local(async move {
            deliver_drop(app, wake, pending).await;
        });
    })
}

struct PendingWebDrop {
    position: DragPosition,
    files: Vec<File>,
    text: Option<String>,
    html: Option<String>,
    uris: Vec<String>,
}

pub(super) fn collect_transfer_files(transfer: &DataTransfer) -> Vec<File> {
    let mut files = Vec::new();
    if let Some(list) = transfer.files() {
        for index in 0..list.length() {
            if let Some(file) = list.get(index) {
                files.push(file);
            }
        }
    }
    files
}

async fn deliver_drop(
    app: Rc<RefCell<AppShell<WebRenderer>>>,
    wake: Rc<dyn Fn()>,
    pending: PendingWebDrop,
) {
    let mut items = Vec::with_capacity(pending.files.len());
    for file in pending.files {
        if let Some(content) = read_dropped_file(file).await {
            publish_incoming_content(content.clone());
            items.push(content);
        }
    }
    let dropped = DroppedData {
        position: Some(pending.position),
        items,
        text: pending.text,
        html: pending.html,
        uris: pending.uris,
        operation: DragOperation::Copy,
    };
    if dropped.is_empty() {
        publish_drag_and_drop_event(DragAndDropServiceEvent::Exited);
        app.borrow_mut().primary().external_drag_exit();
    } else {
        publish_drag_and_drop_event(DragAndDropServiceEvent::Dropped(dropped.clone()));
        let payload: DragAndDropPayload = Rc::new(dropped);
        app.borrow_mut()
            .primary()
            .external_drag_drop(&payload, Some(to_ui_point(pending.position)));
    }
    wake();
}

fn canvas_drag_position(canvas: &HtmlCanvasElement, event: &DragEvent) -> DragPosition {
    let rect = canvas.get_bounding_client_rect();
    let x = (f64::from(event.client_x()) - rect.left()) as f32;
    let y = (f64::from(event.client_y()) - rect.top()) as f32;
    DragPosition::new(x, y)
}

fn to_ui_point(pos: DragPosition) -> Point {
    Point { x: pos.x, y: pos.y }
}

fn build_hover(canvas: &HtmlCanvasElement, event: &DragEvent) -> DragHover {
    let mut kinds = Vec::new();
    if let Some(transfer) = event.data_transfer() {
        let types = transfer.types();
        for index in 0..types.length() {
            let Some(ty) = types.get(index).as_string() else {
                continue;
            };
            let kind = match ty.as_str() {
                "Files" => Some(DragDataKind::Files),
                "text/plain" => Some(DragDataKind::PlainText),
                "text/html" => Some(DragDataKind::Html),
                "text/uri-list" => Some(DragDataKind::Uri),
                other if other.starts_with("image/") => Some(DragDataKind::Image),
                _ => None,
            };
            if let Some(kind) = kind
                && !kinds.contains(&kind)
            {
                kinds.push(kind);
            }
        }
    }
    DragHover::new(kinds)
        .with_position(Some(canvas_drag_position(canvas, event)))
        .with_operation(DragOperation::Copy)
}

pub(super) fn read_transfer_string(transfer: &DataTransfer, mime: &str) -> Option<String> {
    transfer
        .get_data(mime)
        .ok()
        .filter(|value| !value.is_empty())
}

pub(super) fn parse_uri_list(raw: &str) -> Vec<String> {
    raw.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(ToOwned::to_owned)
        .collect()
}

pub(super) async fn read_dropped_file(file: File) -> Option<IncomingContent> {
    let name = file.name();
    let mime_type = file.type_();
    let buffer = match JsFuture::from(file.array_buffer()).await {
        Ok(buffer) => buffer,
        Err(error) => {
            log::warn!("dropped file {name:?} could not be read: {error:?}");
            return None;
        }
    };
    let bytes = js_sys::Uint8Array::new(&buffer).to_vec();
    let mut content = IncomingContent::from_bytes(bytes).with_name(name);
    if !mime_type.is_empty() {
        content = content.with_mime_type(mime_type);
    }
    Some(content)
}
