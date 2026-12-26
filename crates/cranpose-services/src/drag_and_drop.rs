//! Cross-platform drag-and-drop service for receiving external OS drops and
//! starting outgoing drags.
//!
//! Platform hosts publish live hover and drop events through
//! [`publish_drag_and_drop_event`] and register their backend with
//! [`set_platform_drag_and_drop`]. Applications consume the service through
//! [`rememberDragAndDropHover`], [`rememberDragAndDropDrops`],
//! [`rememberDragAndDropEvents`], [`observe_drag_and_drop_events`], and
//! [`start_drag_and_drop`], without platform conditionals.

use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

use cranpose_core::{EventStream, State, rememberEventStream};
use portable_atomic::{AtomicU64, Ordering};
use thiserror::Error;

use crate::{incoming_share::IncomingContent, media::uri_for_path, registry::ServiceRegistry};

const MAX_PENDING_DROPS: usize = 32;

/// Logical window coordinates of a drag-and-drop pointer sample.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DragPosition {
    /// Horizontal offset from the window's top-left corner, in logical pixels.
    pub x: f32,
    /// Vertical offset from the window's top-left corner, in logical pixels.
    pub y: f32,
}

impl DragPosition {
    /// Creates a position at `(x, y)` logical pixels.
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Transfer operation proposed or completed by the operating system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DragOperation {
    /// No operation; the drag was declined or cancelled.
    None,
    /// Copy the dragged data into the target.
    #[default]
    Copy,
    /// Move the dragged data to the target.
    Move,
    /// Create a link or reference to the dragged data.
    Link,
}

/// Broad kind of data advertised by an incoming drag before it is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DragDataKind {
    /// One or more files or document URIs.
    Files,
    /// UTF-8 plain text.
    PlainText,
    /// HTML markup text.
    Html,
    /// Non-file URI or web link.
    Uri,
    /// Raw image data.
    Image,
}

/// Live state of an external drag currently hovering over the application.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DragHover {
    /// Logical window coordinates of the drag pointer when the platform reports them.
    pub position: Option<DragPosition>,
    /// Data kinds advertised by the drag source.
    pub kinds: Vec<DragDataKind>,
    /// Operation currently proposed by the operating system.
    pub operation: DragOperation,
}

impl DragHover {
    /// Creates a hover state carrying the advertised `kinds`.
    #[must_use]
    pub fn new(kinds: Vec<DragDataKind>) -> Self {
        Self {
            position: None,
            kinds,
            operation: DragOperation::Copy,
        }
    }

    /// Attaches logical coordinates to this hover sample.
    #[must_use]
    pub fn with_position(mut self, position: Option<DragPosition>) -> Self {
        self.position = position;
        self
    }

    /// Sets the proposed [`DragOperation`].
    #[must_use]
    pub fn with_operation(mut self, operation: DragOperation) -> Self {
        self.operation = operation;
        self
    }

    /// Whether the drag advertises `kind`.
    #[must_use]
    pub fn has_kind(&self, kind: DragDataKind) -> bool {
        self.kinds.contains(&kind)
    }

    /// Whether the drag advertises files or raw image data.
    #[must_use]
    pub fn has_files(&self) -> bool {
        self.has_kind(DragDataKind::Files) || self.has_kind(DragDataKind::Image)
    }

    /// Whether the drag advertises plain text, HTML, or a URI.
    #[must_use]
    pub fn has_text(&self) -> bool {
        self.has_kind(DragDataKind::PlainText)
            || self.has_kind(DragDataKind::Html)
            || self.has_kind(DragDataKind::Uri)
    }
}

/// Payload delivered when an external drag is dropped onto the application.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DroppedData {
    /// Drop location in logical window coordinates when known.
    pub position: Option<DragPosition>,
    /// Dropped files, content URIs, or raw image payloads.
    pub items: Vec<IncomingContent>,
    /// Dropped UTF-8 plain text when present.
    pub text: Option<String>,
    /// Dropped HTML markup when present.
    pub html: Option<String>,
    /// Dropped non-file URIs (such as `https://` links) when present.
    pub uris: Vec<String>,
    /// Operation accepted by the operating system.
    pub operation: DragOperation,
}

impl DroppedData {
    /// Whether no files, text, HTML, or URIs were delivered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
            && self.text.as_deref().is_none_or(str::is_empty)
            && self.html.as_deref().is_none_or(str::is_empty)
            && self.uris.is_empty()
    }
}

/// One data item offered by an outgoing OS drag started via [`start_drag_and_drop`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutgoingDragItem {
    /// UTF-8 plain text.
    PlainText(String),
    /// HTML markup string.
    Html(String),
    /// Local file URI (`file://...`) or platform content URI.
    FileUri(String),
    /// Non-file URI such as `https://...`.
    Uri(String),
    /// Raw binary payload tagged with a MIME type and optional file name.
    Bytes {
        /// MIME type describing `bytes` (for example `"image/png"`).
        mime_type: String,
        /// Optional display name for targets that save the payload as a file.
        name: Option<String>,
        /// Payload bytes.
        bytes: Vec<u8>,
    },
}

/// Payload passed to [`start_drag_and_drop`] to initiate a native OS drag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingDragData {
    /// One or more items offered to drop targets.
    pub items: Vec<OutgoingDragItem>,
    /// Operations the drag source permits (ordered by preference).
    pub allowed_operations: Vec<DragOperation>,
}

impl Default for OutgoingDragData {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            allowed_operations: vec![DragOperation::Copy],
        }
    }
}

impl OutgoingDragData {
    /// Creates an outgoing drag carrying plain UTF-8 text.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            items: vec![OutgoingDragItem::PlainText(text.into())],
            ..Self::default()
        }
    }

    /// Creates an outgoing drag carrying a URI string.
    #[must_use]
    pub fn uri(uri: impl Into<String>) -> Self {
        Self {
            items: vec![OutgoingDragItem::Uri(uri.into())],
            ..Self::default()
        }
    }

    /// Creates an outgoing drag carrying a local filesystem path as a `file://` URI.
    #[must_use]
    pub fn file(path: &Path) -> Self {
        Self {
            items: vec![OutgoingDragItem::FileUri(uri_for_path(path))],
            ..Self::default()
        }
    }

    /// Creates an outgoing drag carrying raw bytes tagged with `mime_type`.
    #[must_use]
    pub fn bytes(mime_type: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            items: vec![OutgoingDragItem::Bytes {
                mime_type: mime_type.into(),
                name: None,
                bytes,
            }],
            ..Self::default()
        }
    }

    /// Appends an additional [`OutgoingDragItem`].
    #[must_use]
    pub fn with_item(mut self, item: OutgoingDragItem) -> Self {
        self.items.push(item);
        self
    }

    /// Overrides the permitted [`DragOperation`] list.
    #[must_use]
    pub fn with_operations(mut self, operations: Vec<DragOperation>) -> Self {
        self.allowed_operations = operations;
        self
    }
}

/// Drag-and-drop capabilities supported by the active platform host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DragAndDropCapabilities {
    /// Whether external drags from other apps can be dropped onto this app.
    pub can_receive_drop: bool,
    /// Whether [`start_drag_and_drop`] can start a native OS drag out of this app.
    pub can_start_drag: bool,
    /// Whether hover events carry logical window coordinates.
    pub reports_hover_position: bool,
}

/// Error returned when starting an outgoing drag fails synchronously.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum DragAndDropError {
    /// This platform or build cannot initiate outgoing OS drags.
    #[error("outgoing drag and drop is not supported on this platform")]
    Unsupported,
    /// The caller passed an [`OutgoingDragData`] with no items.
    #[error("outgoing drag data must contain at least one item")]
    EmptyData,
    /// Another outgoing OS drag is already active.
    #[error("an outgoing drag operation is already active")]
    Busy,
    /// The platform rejected or failed to start the drag.
    #[error("drag and drop failed: {0}")]
    Failed(String),
}

/// Lifecycle event emitted by the platform drag-and-drop service.
#[derive(Clone, Debug, PartialEq)]
pub enum DragAndDropServiceEvent {
    /// An external OS drag entered the window.
    Entered(DragHover),
    /// An external OS drag moved inside the window.
    Moved(DragHover),
    /// An external OS drag left the window or was cancelled without dropping.
    Exited,
    /// An external OS drag dropped its payload onto the window.
    Dropped(DroppedData),
    /// An outgoing OS drag started via [`start_drag_and_drop`] finished.
    OutgoingFinished(DragOperation),
}

/// Platform backend behind [`drag_and_drop_capabilities`] and [`start_drag_and_drop`].
pub trait DragAndDropBackend: Send + Sync {
    /// Reports which drag-and-drop operations the host supports.
    fn capabilities(&self) -> DragAndDropCapabilities;

    /// Initiates a native OS drag operation carrying `data`.
    fn start_drag(&self, data: OutgoingDragData) -> Result<(), DragAndDropError> {
        let _ = data;
        Err(DragAndDropError::Unsupported)
    }
}

/// Shared handle to a [`DragAndDropBackend`].
pub type DragAndDropBackendRef = Arc<dyn DragAndDropBackend>;

type EventObserverFn = Arc<dyn Fn(DragAndDropServiceEvent) + Send + Sync>;
type HoverObserverFn = Arc<dyn Fn(Option<DragHover>) + Send + Sync>;

struct DragHubState {
    hover: Option<DragHover>,
    event_observers: Vec<(u64, EventObserverFn)>,
    hover_observers: Vec<(u64, HoverObserverFn)>,
    drop_backlog: VecDeque<DroppedData>,
}

static PLATFORM_BACKEND: ServiceRegistry<dyn DragAndDropBackend> = ServiceRegistry::new();
static NEXT_OBSERVER_ID: AtomicU64 = AtomicU64::new(1);
static DRAG_HUB: Mutex<DragHubState> = Mutex::new(DragHubState {
    hover: None,
    event_observers: Vec::new(),
    hover_observers: Vec::new(),
    drop_backlog: VecDeque::new(),
});

fn lock_hub() -> std::sync::MutexGuard<'static, DragHubState> {
    DRAG_HUB.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy)]
enum ObserverKind {
    Event,
    Hover,
}

/// Keeps a drag-and-drop service observer registered until dropped.
pub struct DragAndDropObserver {
    id: u64,
    kind: ObserverKind,
}

impl Drop for DragAndDropObserver {
    fn drop(&mut self) {
        let mut hub = lock_hub();
        match self.kind {
            ObserverKind::Event => hub.event_observers.retain(|(id, _)| *id != self.id),
            ObserverKind::Hover => hub.hover_observers.retain(|(id, _)| *id != self.id),
        }
    }
}

/// Installs the platform [`DragAndDropBackend`].
pub fn set_platform_drag_and_drop(backend: DragAndDropBackendRef) {
    PLATFORM_BACKEND.set(backend);
}

/// Removes the installed platform [`DragAndDropBackend`].
pub fn clear_platform_drag_and_drop() {
    PLATFORM_BACKEND.clear();
}

/// Returns the active platform's [`DragAndDropCapabilities`].
#[must_use]
pub fn drag_and_drop_capabilities() -> DragAndDropCapabilities {
    PLATFORM_BACKEND
        .get()
        .map_or_else(DragAndDropCapabilities::default, |backend| {
            backend.capabilities()
        })
}

/// Whether this platform supports receiving or initiating OS drag-and-drop transfers.
#[must_use]
pub fn drag_and_drop_supported() -> bool {
    let caps = drag_and_drop_capabilities();
    caps.can_receive_drop || caps.can_start_drag
}

/// Starts an outgoing native OS drag carrying `data`.
pub fn start_drag_and_drop(data: OutgoingDragData) -> Result<(), DragAndDropError> {
    if data.items.is_empty() {
        return Err(DragAndDropError::EmptyData);
    }
    let Some(backend) = PLATFORM_BACKEND.get() else {
        return Err(DragAndDropError::Unsupported);
    };
    backend.start_drag(data)
}

/// Returns the current external drag hover state, or `None` when idle.
#[must_use]
pub fn drag_and_drop_hover() -> Option<DragHover> {
    lock_hub().hover.clone()
}

/// Publishes an event from the platform drag-and-drop host.
///
/// Callable from any thread. Hover transitions update [`drag_and_drop_hover`];
/// drops that arrive before any event/drop observer is registered wait in a
/// bounded backlog and replay to the first subscriber.
pub fn publish_drag_and_drop_event(event: DragAndDropServiceEvent) {
    let (event_observers, hover_update) = {
        let mut hub = lock_hub();
        let hover_update = match &event {
            DragAndDropServiceEvent::Entered(hover) | DragAndDropServiceEvent::Moved(hover) => {
                hub.hover = Some(hover.clone());
                Some(Some(hover.clone()))
            }
            DragAndDropServiceEvent::Exited | DragAndDropServiceEvent::Dropped(_) => {
                let changed = hub.hover.take().is_some();
                changed.then_some(None)
            }
            DragAndDropServiceEvent::OutgoingFinished(_) => None,
        };
        let event_observers: Vec<EventObserverFn> = hub
            .event_observers
            .iter()
            .map(|(_, cb)| Arc::clone(cb))
            .collect();
        if event_observers.is_empty()
            && let DragAndDropServiceEvent::Dropped(data) = &event
        {
            while hub.drop_backlog.len() >= MAX_PENDING_DROPS {
                hub.drop_backlog.pop_front();
            }
            hub.drop_backlog.push_back(data.clone());
        }
        let hover_observers: Vec<HoverObserverFn> = if hover_update.is_some() {
            hub.hover_observers
                .iter()
                .map(|(_, cb)| Arc::clone(cb))
                .collect()
        } else {
            Vec::new()
        };
        (
            event_observers,
            hover_update.map(|next| (next, hover_observers)),
        )
    };

    if let Some((next_hover, hover_observers)) = hover_update {
        for observer in hover_observers {
            observer(next_hover.clone());
        }
    }
    if let Some((last, rest)) = event_observers.split_last() {
        for observer in rest {
            observer(event.clone());
        }
        last(event);
    }
}

/// Discards live hover state and any queued drops. Used by tests and host teardown.
pub fn clear_drag_and_drop_events() {
    let mut hub = lock_hub();
    hub.hover = None;
    hub.drop_backlog.clear();
}

/// Registers an observer for all [`DragAndDropServiceEvent`] notifications,
/// replaying any drops that arrived before an observer registered.
pub fn observe_drag_and_drop_events(
    observer: impl Fn(DragAndDropServiceEvent) + Send + Sync + 'static,
) -> DragAndDropObserver {
    let id = NEXT_OBSERVER_ID.fetch_add(1, Ordering::Relaxed);
    let cb: EventObserverFn = Arc::new(observer);
    let replay = {
        let mut hub = lock_hub();
        hub.event_observers.push((id, Arc::clone(&cb)));
        std::mem::take(&mut hub.drop_backlog)
    };
    for dropped in replay {
        cb(DragAndDropServiceEvent::Dropped(dropped));
    }
    DragAndDropObserver {
        id,
        kind: ObserverKind::Event,
    }
}

/// Registers an observer that receives dropped payloads, replaying any queued
/// drops that arrived before a subscriber registered.
pub fn observe_drag_and_drop_drops(
    observer: impl Fn(DroppedData) + Send + Sync + 'static,
) -> DragAndDropObserver {
    observe_drag_and_drop_events(move |event| {
        if let DragAndDropServiceEvent::Dropped(data) = event {
            observer(data);
        }
    })
}

/// Registers an observer for live [`DragHover`] changes without consuming queued drops.
pub fn observe_drag_and_drop_hover(
    observer: impl Fn(Option<DragHover>) + Send + Sync + 'static,
) -> DragAndDropObserver {
    let id = NEXT_OBSERVER_ID.fetch_add(1, Ordering::Relaxed);
    let cb: HoverObserverFn = Arc::new(observer);
    lock_hub().hover_observers.push((id, cb));
    DragAndDropObserver {
        id,
        kind: ObserverKind::Hover,
    }
}

/// Observes live external drag hover state for as long as this call stays in the composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberDragAndDropHover() -> State<Option<DragHover>> {
    let updates = rememberEventStream((), |sender| {
        observe_drag_and_drop_hover(move |hover| sender.send(hover))
    });
    cranpose_core::collectAsState(updates, (), drag_and_drop_hover())
}

/// Collects all [`DragAndDropServiceEvent`] updates scoped to the composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberDragAndDropEvents() -> EventStream<DragAndDropServiceEvent> {
    rememberEventStream((), |sender| {
        observe_drag_and_drop_events(move |event| sender.send(event))
    })
}

/// Collects dropped [`DroppedData`] payloads scoped to the composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberDragAndDropDrops() -> EventStream<DroppedData> {
    rememberEventStream((), |sender| {
        observe_drag_and_drop_drops(move |data| sender.send(data))
    })
}
