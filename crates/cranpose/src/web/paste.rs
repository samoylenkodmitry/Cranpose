use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_services::{ClipboardData, has_clipboard_paste_observers, publish_clipboard_paste};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{ClipboardEvent, DataTransfer};

use super::{
    drop::{collect_transfer_files, parse_uri_list, read_dropped_file, read_transfer_string},
    renderer::WebRenderer,
};

// Whether `event` pastes files into an app that observes pastes. Copied text often
// comes with HTML and a picture of itself, as from a table: a field takes its text.
// A copied file comes with its name as plain text at most.
pub(super) fn brings_files(event: &web_sys::Event) -> bool {
    has_clipboard_paste_observers()
        && event
            .dyn_ref::<ClipboardEvent>()
            .and_then(ClipboardEvent::clipboard_data)
            .is_some_and(|transfer| holds_files(&transfer))
}

fn holds_files(transfer: &DataTransfer) -> bool {
    transfer.files().is_some_and(|files| files.length() > 0)
        && read_transfer_string(transfer, "text/html").is_none()
}

// Takes a paste that no editable element of the page keeps for itself.
pub(super) fn handle(
    event: &ClipboardEvent,
    document: &web_sys::Document,
    app: &Rc<RefCell<AppShell<WebRenderer>>>,
    request_frame: &Rc<dyn Fn()>,
) {
    let Some(transfer) = event.clipboard_data() else {
        return;
    };
    let text = read_transfer_string(&transfer, "text/plain");
    if !brings_files(event)
        && let Some(plain) = &text
        && let Ok(mut app) = app.try_borrow_mut()
        && app.on_paste(plain)
    {
        super::dom_listeners::clear_active_editor_composition(document);
        event.prevent_default();
        request_frame();
        return;
    }
    if !has_clipboard_paste_observers() {
        return;
    }
    event.prevent_default();
    let files = collect_transfer_files(&transfer);
    let mut data = ClipboardData {
        items: Vec::with_capacity(files.len()),
        text,
        html: read_transfer_string(&transfer, "text/html"),
        uris: read_transfer_string(&transfer, "text/uri-list")
            .map_or_default(|raw| parse_uri_list(&raw)),
    };
    let request_frame = Rc::clone(request_frame);
    spawn_local(async move {
        for file in files {
            data.items.extend(read_dropped_file(file).await);
        }
        publish_clipboard_paste(data);
        request_frame();
    });
}
