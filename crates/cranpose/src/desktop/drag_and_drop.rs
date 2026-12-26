use std::{
    io,
    rc::Rc,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use cranpose_app_shell::SurfaceMut;
use cranpose_render_common::Renderer;
use cranpose_services::{
    DragAndDropBackend, DragAndDropCapabilities, DragAndDropError, DragAndDropServiceEvent,
    DragDataKind, DragHover, DragOperation, DragPosition, DroppedData, IncomingContent,
    OutgoingDragData, OutgoingDragItem, path_from_uri, publish_drag_and_drop_event,
    publish_incoming_content, set_platform_drag_and_drop,
};
use cranpose_ui::{DragAndDropPayload, Point};
use winit::{
    data_transfer::{
        DataTransferId, DataTransferSendBuilder, SendData, TransferType, TypeHint, TypedData,
    },
    dpi::PhysicalPosition,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, AsyncRequestSerial, DndAction, EventLoopProxy},
    window::Window,
};

struct OutgoingSlot {
    pending: Mutex<Option<OutgoingDragData>>,
    active: AtomicBool,
    proxy: EventLoopProxy,
}

impl DragAndDropBackend for OutgoingSlot {
    fn capabilities(&self) -> DragAndDropCapabilities {
        DragAndDropCapabilities {
            can_receive_drop: true,
            can_start_drag: true,
            reports_hover_position: true,
        }
    }

    fn start_drag(&self, data: OutgoingDragData) -> Result<(), DragAndDropError> {
        if !data.items.iter().any(can_be_sent) {
            return Err(DragAndDropError::Unsupported);
        }
        if self.active.load(Ordering::Acquire) {
            return Err(DragAndDropError::Busy);
        }
        let mut guard = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.is_some() {
            return Err(DragAndDropError::Busy);
        }
        *guard = Some(data);
        drop(guard);
        self.proxy.wake_up();
        Ok(())
    }
}

struct ActiveIncoming {
    id: DataTransferId,
    kinds: Vec<DragDataKind>,
    last_position: Option<DragPosition>,
    operation: DragOperation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FetchKind {
    UriList,
    PlainText,
    Html,
    Image,
}

struct PendingDrop {
    id: DataTransferId,
    position: Option<DragPosition>,
    operation: DragOperation,
    pending_serials: Vec<(AsyncRequestSerial, FetchKind)>,
    waiting_data: Vec<(FetchKind, Arc<dyn TypedData>)>,
    items: Vec<IncomingContent>,
    text: Option<String>,
    html: Option<String>,
    uris: Vec<String>,
}

pub(crate) struct DesktopDragAndDrop {
    outgoing: Arc<OutgoingSlot>,
    active: Option<ActiveIncoming>,
    pending_drops: Vec<PendingDrop>,
}

impl DesktopDragAndDrop {
    pub(crate) fn new(proxy: EventLoopProxy) -> Self {
        let outgoing = Arc::new(OutgoingSlot {
            pending: Mutex::new(None),
            active: AtomicBool::new(false),
            proxy,
        });
        set_platform_drag_and_drop(Arc::clone(&outgoing) as _);
        Self {
            outgoing,
            active: None,
            pending_drops: Vec::new(),
        }
    }

    pub(crate) fn drain_outgoing(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        window: Option<&dyn Window>,
    ) {
        let data = self
            .outgoing
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(data) = data else {
            return;
        };
        let Some(window) = window else {
            publish_drag_and_drop_event(DragAndDropServiceEvent::OutgoingFinished(
                DragOperation::None,
            ));
            return;
        };
        let actions = to_winit_actions(&data.allowed_operations);
        let Some(send_data) = build_send_data(data) else {
            publish_drag_and_drop_event(DragAndDropServiceEvent::OutgoingFinished(
                DragOperation::None,
            ));
            return;
        };
        self.outgoing.active.store(true, Ordering::Release);
        if let Err(error) = event_loop.start_drag(window.id(), send_data, &actions, None) {
            self.outgoing.active.store(false, Ordering::Release);
            log::debug!("outgoing desktop drag failed to start: {error}");
            publish_drag_and_drop_event(DragAndDropServiceEvent::OutgoingFinished(
                DragOperation::None,
            ));
        }
    }

    pub(crate) fn handle<R>(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        window: &dyn Window,
        event: &WindowEvent,
        surface: &mut SurfaceMut<'_, R>,
    ) -> bool
    where
        R: Renderer,
        R::Error: std::fmt::Debug,
    {
        let handled = match event {
            WindowEvent::DragEntered { id, position } => {
                self.on_entered(event_loop, *id, *position, window.scale_factor(), surface);
                true
            }
            WindowEvent::DragPosition {
                id,
                position,
                proposed_action,
            } => {
                self.on_position(
                    *id,
                    *position,
                    *proposed_action,
                    window.scale_factor(),
                    surface,
                );
                true
            }
            WindowEvent::DragLeft { id } => {
                self.on_left(*id, surface);
                true
            }
            WindowEvent::DragDropped {
                id,
                proposed_action,
            } => {
                self.on_dropped(event_loop, *id, *proposed_action, surface);
                true
            }
            WindowEvent::DataTransferReceived { id, serial, value } => {
                self.on_received(*id, *serial, Arc::clone(value), surface);
                true
            }
            WindowEvent::OutgoingDragDropped { action, .. } => {
                self.outgoing.active.store(false, Ordering::Release);
                publish_drag_and_drop_event(DragAndDropServiceEvent::OutgoingFinished(
                    action.map_or(DragOperation::None, from_winit_action),
                ));
                true
            }
            WindowEvent::OutgoingDragCanceled { .. } => {
                self.outgoing.active.store(false, Ordering::Release);
                publish_drag_and_drop_event(DragAndDropServiceEvent::OutgoingFinished(
                    DragOperation::None,
                ));
                true
            }
            _ => false,
        };
        if handled {
            window.request_redraw();
        }
        handled
    }

    fn on_entered<R>(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        id: DataTransferId,
        position: Option<PhysicalPosition<f64>>,
        scale_factor: f64,
        surface: &mut SurfaceMut<'_, R>,
    ) where
        R: Renderer,
        R::Error: std::fmt::Debug,
    {
        let kinds = advertised_kinds(event_loop, id);
        if kinds.is_empty() {
            return;
        }
        if let Err(error) = event_loop.set_valid_dnd_actions(id, &[DndAction::Copy]) {
            log::debug!("drag transfer could not be accepted: {error}");
        }
        let logical = position.map(|pos| logical_position(pos, scale_factor));
        let hover = DragHover::new(kinds.clone())
            .with_position(logical)
            .with_operation(DragOperation::Copy);
        self.active = Some(ActiveIncoming {
            id,
            kinds,
            last_position: logical,
            operation: DragOperation::Copy,
        });
        publish_drag_and_drop_event(DragAndDropServiceEvent::Entered(hover.clone()));
        surface.external_drag_hover(Rc::new(hover), logical.map(to_ui_point));
    }

    fn on_position<R>(
        &mut self,
        id: DataTransferId,
        position: PhysicalPosition<f64>,
        proposed_action: Option<DndAction>,
        scale_factor: f64,
        surface: &mut SurfaceMut<'_, R>,
    ) where
        R: Renderer,
        R::Error: std::fmt::Debug,
    {
        let logical = logical_position(position, scale_factor);
        let operation = proposed_action.map_or(DragOperation::Copy, from_winit_action);
        let kinds = match self.active.as_mut() {
            Some(active) if active.id == id => {
                active.last_position = Some(logical);
                active.operation = operation;
                active.kinds.clone()
            }
            _ => return,
        };
        let hover = DragHover::new(kinds)
            .with_position(Some(logical))
            .with_operation(operation);
        publish_drag_and_drop_event(DragAndDropServiceEvent::Moved(hover.clone()));
        surface.external_drag_hover(Rc::new(hover), Some(to_ui_point(logical)));
    }

    fn on_left<R>(&mut self, id: DataTransferId, surface: &mut SurfaceMut<'_, R>)
    where
        R: Renderer,
        R::Error: std::fmt::Debug,
    {
        if self.active.as_ref().is_some_and(|active| active.id == id) {
            self.active = None;
            publish_drag_and_drop_event(DragAndDropServiceEvent::Exited);
            surface.external_drag_exit();
        }
    }

    fn on_dropped<R>(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
        id: DataTransferId,
        proposed_action: Option<DndAction>,
        surface: &mut SurfaceMut<'_, R>,
    ) where
        R: Renderer,
        R::Error: std::fmt::Debug,
    {
        let active = self.active.take().filter(|active| active.id == id);
        let kinds = active.as_ref().map_or_else(
            || advertised_kinds(event_loop, id),
            |entry| entry.kinds.clone(),
        );
        let position = active.as_ref().and_then(|entry| entry.last_position);
        let operation = proposed_action
            .map(from_winit_action)
            .or_else(|| active.as_ref().map(|entry| entry.operation))
            .unwrap_or(DragOperation::Copy);

        let mut pending_serials = Vec::new();
        let has_uris = kinds.contains(&DragDataKind::Files) || kinds.contains(&DragDataKind::Uri);
        if has_uris && let Ok(serial) = event_loop.fetch_data_transfer(id, &TypeHint::UriList) {
            pending_serials.push((serial, FetchKind::UriList));
        }
        if kinds.contains(&DragDataKind::PlainText)
            && let Ok(serial) = event_loop.fetch_data_transfer(id, &TypeHint::Plaintext)
        {
            pending_serials.push((serial, FetchKind::PlainText));
        }
        if kinds.contains(&DragDataKind::Html)
            && let Ok(serial) = event_loop.fetch_data_transfer(id, &TypeHint::Html)
        {
            pending_serials.push((serial, FetchKind::Html));
        }
        if !has_uris
            && kinds.contains(&DragDataKind::Image)
            && let Ok(serial) = event_loop.fetch_data_transfer(
                id,
                &TypeHint::Image {
                    extension_hint: None,
                },
            )
        {
            pending_serials.push((serial, FetchKind::Image));
        }

        if pending_serials.is_empty() {
            publish_drag_and_drop_event(DragAndDropServiceEvent::Exited);
            surface.external_drag_exit();
            return;
        }
        self.pending_drops.push(PendingDrop {
            id,
            position,
            operation,
            pending_serials,
            waiting_data: Vec::new(),
            items: Vec::new(),
            text: None,
            html: None,
            uris: Vec::new(),
        });
    }

    fn on_received<R>(
        &mut self,
        id: DataTransferId,
        serial: AsyncRequestSerial,
        value: Arc<dyn TypedData>,
        surface: &mut SurfaceMut<'_, R>,
    ) where
        R: Renderer,
        R::Error: std::fmt::Debug,
    {
        if let Some(drop) = self.pending_drops.iter_mut().find(|drop| drop.id == id) {
            let kind = drop
                .pending_serials
                .iter()
                .position(|(pending, _)| *pending == serial)
                .map(|index| drop.pending_serials.remove(index).1)
                .or_else(|| fetch_kind_for_hint(value.type_().hint()));
            if let Some(kind) = kind {
                drop.waiting_data.push((kind, value));
            }
        }
        let mut finished = Vec::new();
        self.pending_drops.retain_mut(|drop| {
            drain_drop_data(drop);
            if drop.pending_serials.is_empty() && drop.waiting_data.is_empty() {
                let data = DroppedData {
                    position: drop.position,
                    items: std::mem::take(&mut drop.items),
                    text: drop.text.take(),
                    html: drop.html.take(),
                    uris: std::mem::take(&mut drop.uris),
                    operation: drop.operation,
                };
                finished.push(data);
                false
            } else {
                true
            }
        });
        for dropped in finished {
            let local = dropped.position.map(to_ui_point);
            if dropped.is_empty() {
                publish_drag_and_drop_event(DragAndDropServiceEvent::Exited);
                surface.external_drag_exit();
            } else {
                for item in &dropped.items {
                    publish_incoming_content(item.clone());
                }
                publish_drag_and_drop_event(DragAndDropServiceEvent::Dropped(dropped.clone()));
                let payload: DragAndDropPayload = Rc::new(dropped);
                surface.external_drag_drop(&payload, local);
            }
        }
    }
}

fn drain_drop_data(drop: &mut PendingDrop) {
    let mut still_waiting = Vec::new();
    for (kind, data) in std::mem::take(&mut drop.waiting_data) {
        let blocked = match kind {
            FetchKind::UriList => drain_uri_list(drop, data.as_ref()),
            FetchKind::PlainText => drain_string(&mut drop.text, data.as_ref(), "plain text"),
            FetchKind::Html => drain_string(&mut drop.html, data.as_ref(), "HTML"),
            FetchKind::Image => drain_image(drop, data.as_ref()),
        };
        if blocked {
            still_waiting.push((kind, data));
        }
    }
    drop.waiting_data = still_waiting;
}

fn drain_uri_list(drop: &mut PendingDrop, data: &dyn TypedData) -> bool {
    match data.try_as_uris() {
        Ok(uris) => {
            for uri in uris {
                match path_from_uri(&uri) {
                    Some(path) => drop.items.push(IncomingContent::from_file(&path)),
                    None if !uri.trim().is_empty() => drop.uris.push(uri),
                    None => {}
                }
            }
            false
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => true,
        Err(error) => {
            log::debug!("dropped URI list could not be decoded: {error}");
            false
        }
    }
}

fn drain_string(slot: &mut Option<String>, data: &dyn TypedData, label: &str) -> bool {
    match data.try_as_string() {
        Ok(value) => {
            if !value.is_empty() {
                *slot = Some(value);
            }
            false
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => true,
        Err(error) => {
            log::debug!("dropped {label} could not be decoded: {error}");
            false
        }
    }
}

fn drain_image(drop: &mut PendingDrop, data: &dyn TypedData) -> bool {
    match data.try_as_bytes() {
        Ok(bytes) => {
            if !bytes.is_empty() {
                let ext = match data.type_().hint() {
                    Some(TypeHint::Image {
                        extension_hint: Some(ext),
                    }) => ext,
                    _ => "png",
                };
                drop.items.push(
                    IncomingContent::from_bytes(bytes)
                        .with_name(format!("dropped.{ext}"))
                        .with_mime_type(mime_for_image_ext(ext)),
                );
            }
            false
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => true,
        Err(error) => {
            log::debug!("dropped image could not be decoded: {error}");
            false
        }
    }
}

fn mime_for_image_ext(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "image/png",
    }
}

fn advertised_kinds(event_loop: &dyn ActiveEventLoop, id: DataTransferId) -> Vec<DragDataKind> {
    let Ok(transfer) = event_loop.data_transfer(id) else {
        return Vec::new();
    };
    let mut kinds = Vec::new();
    if transfer.has_type(&TypeHint::UriList) {
        kinds.push(DragDataKind::Files);
    }
    if transfer.has_type(&TypeHint::Plaintext) {
        kinds.push(DragDataKind::PlainText);
    }
    if transfer.has_type(&TypeHint::Html) {
        kinds.push(DragDataKind::Html);
    }
    if transfer.has_type(&TypeHint::Image {
        extension_hint: None,
    }) {
        kinds.push(DragDataKind::Image);
    }
    kinds
}

fn fetch_kind_for_hint(hint: Option<TypeHint>) -> Option<FetchKind> {
    match hint? {
        TypeHint::UriList => Some(FetchKind::UriList),
        TypeHint::Plaintext => Some(FetchKind::PlainText),
        TypeHint::Html => Some(FetchKind::Html),
        TypeHint::Image { .. } => Some(FetchKind::Image),
        _ => None,
    }
}

fn logical_position(pos: PhysicalPosition<f64>, scale_factor: f64) -> DragPosition {
    let logical = pos.to_logical::<f32>(scale_factor.max(f64::EPSILON));
    DragPosition::new(logical.x, logical.y)
}

fn to_ui_point(pos: DragPosition) -> Point {
    Point { x: pos.x, y: pos.y }
}

fn from_winit_action(action: DndAction) -> DragOperation {
    match action {
        DndAction::Copy => DragOperation::Copy,
        DndAction::Move => DragOperation::Move,
        DndAction::Link => DragOperation::Link,
        _ => DragOperation::None,
    }
}

fn to_winit_actions(operations: &[DragOperation]) -> Vec<DndAction> {
    let mut out: Vec<DndAction> = operations
        .iter()
        .filter_map(|op| match op {
            DragOperation::Copy => Some(DndAction::Copy),
            DragOperation::Move => Some(DndAction::Move),
            DragOperation::Link => Some(DndAction::Link),
            DragOperation::None => None,
        })
        .collect();
    if out.is_empty() {
        out.push(DndAction::Copy);
    }
    out
}

// winit names no type for bytes that are not an image.
fn can_be_sent(item: &OutgoingDragItem) -> bool {
    !matches!(item, OutgoingDragItem::Bytes { mime_type, .. } if !mime_type.starts_with("image/"))
}

#[derive(Debug, Default)]
struct OutgoingSendState {
    uris: Vec<String>,
    text: Option<String>,
    html: Option<String>,
    image: Option<Vec<u8>>,
    image_ext: Option<&'static str>,
}

impl OutgoingSendState {
    fn from_outgoing(data: OutgoingDragData) -> Option<Self> {
        let mut state = Self::default();
        for item in data.items {
            match item {
                OutgoingDragItem::PlainText(value) => state.text = Some(value),
                OutgoingDragItem::Html(value) => state.html = Some(value),
                OutgoingDragItem::FileUri(uri) | OutgoingDragItem::Uri(uri) => state.uris.push(uri),
                OutgoingDragItem::Bytes {
                    mime_type, bytes, ..
                } if mime_type.starts_with("image/") => {
                    state.image_ext = image_ext_for_mime(&mime_type);
                    state.image = Some(bytes);
                }
                OutgoingDragItem::Bytes { .. } => {}
            }
        }
        let non_empty = !state.uris.is_empty()
            || state.text.is_some()
            || state.html.is_some()
            || state.image.is_some();
        non_empty.then_some(state)
    }
}

fn image_ext_for_mime(mime: &str) -> Option<&'static str> {
    match mime {
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/png" => Some("png"),
        _ => None,
    }
}

fn build_send_data(
    data: OutgoingDragData,
) -> Option<Box<dyn winit::data_transfer::DataTransferSend>> {
    let state = OutgoingSendState::from_outgoing(data)?;
    let has_uris = !state.uris.is_empty();
    let has_text = state.text.is_some();
    let has_html = state.html.is_some();
    let has_image = state.image.is_some();
    let image_ext = state.image_ext;
    let mut builder = DataTransferSendBuilder::new(state);
    if has_uris {
        builder.add_type(
            TypeHint::UriList,
            |state: &OutgoingSendState, _: &dyn TransferType| {
                Some(SendData::Uris(state.uris.clone()))
            },
        );
    }
    if has_text {
        builder.add_type(
            TypeHint::Plaintext,
            |state: &OutgoingSendState, _: &dyn TransferType| state.text.clone(),
        );
    }
    if has_html {
        builder.add_type(
            TypeHint::Html,
            |state: &OutgoingSendState, _: &dyn TransferType| state.html.clone(),
        );
    }
    if has_image {
        builder.add_type(
            TypeHint::Image {
                extension_hint: image_ext,
            },
            |state: &OutgoingSendState, _: &dyn TransferType| state.image.clone(),
        );
    }
    Some(builder.build())
}

#[cfg(test)]
#[path = "tests/drag_and_drop_tests.rs"]
mod tests;
