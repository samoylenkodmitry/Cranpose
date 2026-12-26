//! Cross-platform rich clipboard service for reading and writing text, HTML,
//! images, URIs, and files, and for receiving host-delivered paste events.
//!
//! Desktop, Android, and iOS hosts read the system clipboard synchronously
//! through [`read_clipboard`] and write rich payloads through
//! [`write_clipboard`]. Asynchronous or browser hosts publish incoming paste
//! payloads through [`publish_clipboard_paste`] and support
//! [`request_clipboard_paste`], which applications collect via
//! [`rememberClipboardPastes`] or [`observe_clipboard_pastes`] without
//! platform conditionals.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use cranpose_core::{EventStream, rememberEventStream};
use portable_atomic::{AtomicU64, Ordering};
use thiserror::Error;

use crate::{incoming_share::IncomingContent, registry::ServiceRegistry};

/// Rich payload read from the OS clipboard or delivered by a platform paste event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardData {
    /// Copied files, content URIs, images, videos, or other binary payloads.
    pub items: Vec<IncomingContent>,
    /// UTF-8 plain text when present.
    pub text: Option<String>,
    /// HTML markup when present.
    pub html: Option<String>,
    /// Non-file URIs (such as `https://` links) when present.
    pub uris: Vec<String>,
}

impl ClipboardData {
    /// Creates a clipboard payload carrying plain UTF-8 text.
    #[must_use]
    pub fn from_text(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            text: (!text.is_empty()).then_some(text),
            ..Self::default()
        }
    }

    /// Creates a clipboard payload carrying HTML markup and an optional plain-text fallback.
    #[must_use]
    pub fn from_html(html: impl Into<String>, text: Option<String>) -> Self {
        let html = html.into();
        Self {
            html: (!html.is_empty()).then_some(html),
            text: text.filter(|value| !value.is_empty()),
            ..Self::default()
        }
    }

    /// Creates a clipboard payload carrying binary or file items.
    #[must_use]
    pub fn from_items(items: Vec<IncomingContent>) -> Self {
        Self {
            items,
            ..Self::default()
        }
    }

    /// Whether no files, media, text, HTML, or URIs are present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
            && self.text.as_deref().is_none_or(str::is_empty)
            && self.html.as_deref().is_none_or(str::is_empty)
            && self.uris.is_empty()
    }

    /// Whether at least one file, image, video, or binary item is present.
    #[must_use]
    pub fn has_items(&self) -> bool {
        !self.items.is_empty()
    }

    /// Whether plain text, HTML, or a URI is present.
    #[must_use]
    pub fn has_text(&self) -> bool {
        self.text.as_deref().is_some_and(|value| !value.is_empty())
            || self.html.as_deref().is_some_and(|value| !value.is_empty())
            || !self.uris.is_empty()
    }
}

/// Raw 8-bit RGBA image pixels to write to the system clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardImage {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Tightly packed RGBA8 pixel bytes (`width * height * 4`).
    pub rgba: Vec<u8>,
}

impl ClipboardImage {
    /// Creates an RGBA8 clipboard image when dimensions are non-zero and `rgba`
    /// matches `width * height * 4` bytes.
    #[must_use]
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let expected = usize::try_from(width)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)?
            .checked_mul(4)?;
        (rgba.len() == expected).then_some(Self {
            width,
            height,
            rgba,
        })
    }
}

/// Rich payload written to the system clipboard via [`write_clipboard`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardWriteData {
    /// Plain UTF-8 text representation.
    pub text: Option<String>,
    /// HTML markup representation (paired with `text` as plain-text fallback when present).
    pub html: Option<String>,
    /// Raw RGBA8 image pixels.
    pub image: Option<ClipboardImage>,
    /// Local filesystem paths to place on the clipboard as a file list.
    pub files: Vec<PathBuf>,
}

impl ClipboardWriteData {
    /// Creates a clipboard write carrying plain UTF-8 text.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::default()
        }
    }

    /// Creates a clipboard write carrying HTML markup with an optional plain-text fallback.
    #[must_use]
    pub fn html(html: impl Into<String>, fallback_text: Option<String>) -> Self {
        Self {
            text: fallback_text,
            html: Some(html.into()),
            ..Self::default()
        }
    }

    /// Creates a clipboard write carrying an RGBA8 image.
    #[must_use]
    pub fn image(image: ClipboardImage) -> Self {
        Self {
            image: Some(image),
            ..Self::default()
        }
    }

    /// Creates a clipboard write carrying local filesystem paths.
    #[must_use]
    pub fn files(files: Vec<PathBuf>) -> Self {
        Self {
            files,
            ..Self::default()
        }
    }

    /// Whether no text, HTML, image, or file paths are set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.as_deref().is_none_or(str::is_empty)
            && self.html.as_deref().is_none_or(str::is_empty)
            && self.image.is_none()
            && self.files.is_empty()
    }
}

/// Rich clipboard capabilities supported by the active platform host.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClipboardCapabilities {
    /// Whether [`read_clipboard`] can read the OS clipboard synchronously.
    pub can_read_sync: bool,
    /// Whether the host can read copied files or content URIs.
    pub can_read_files: bool,
    /// Whether the host can read raw image payloads from the clipboard.
    pub can_read_images: bool,
    /// Whether the host can read HTML markup from the clipboard.
    pub can_read_html: bool,
    /// Whether [`write_clipboard`] supports writing rich payloads.
    pub can_write_rich: bool,
    /// Whether the host delivers asynchronous paste events to [`rememberClipboardPastes`].
    pub emits_paste_events: bool,
}

impl ClipboardCapabilities {
    /// Capabilities for a native host supporting synchronous rich reads and writes.
    #[must_use]
    pub const fn full_sync() -> Self {
        Self {
            can_read_sync: true,
            can_read_files: true,
            can_read_images: true,
            can_read_html: true,
            can_write_rich: true,
            emits_paste_events: false,
        }
    }
}

/// Error returned by rich clipboard service operations.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ClipboardError {
    /// This platform or build does not support the requested clipboard operation.
    #[error("rich clipboard is not supported on this platform")]
    Unsupported,
    /// The clipboard contained no readable content, or the write payload was empty.
    #[error("clipboard payload is empty")]
    Empty,
    /// The host or user denied clipboard access.
    #[error("clipboard permission denied")]
    PermissionDenied,
    /// The platform clipboard operation failed.
    #[error("clipboard operation failed: {0}")]
    Failed(String),
}

/// Platform backend behind [`read_clipboard`], [`write_clipboard`], and [`request_clipboard_paste`].
pub trait ClipboardBackend: Send + Sync {
    /// Reports which rich clipboard operations this host supports.
    fn capabilities(&self) -> ClipboardCapabilities;

    /// Reads the current OS clipboard contents synchronously when supported.
    fn read(&self) -> Result<ClipboardData, ClipboardError> {
        Err(ClipboardError::Unsupported)
    }

    /// Writes `data` to the OS clipboard.
    fn write(&self, data: &ClipboardWriteData) -> Result<(), ClipboardError> {
        let _ = data;
        Err(ClipboardError::Unsupported)
    }

    /// Requests an asynchronous paste delivery (for example via browser Clipboard API).
    ///
    /// Hosts that deliver pastes asynchronously publish the resulting payload
    /// through [`publish_clipboard_paste`]. Synchronous hosts fall back to
    /// [`read`](Self::read) and publish immediately.
    fn request_paste(&self) -> Result<(), ClipboardError> {
        let data = self.read()?;
        if data.is_empty() {
            return Err(ClipboardError::Empty);
        }
        publish_clipboard_paste(data);
        Ok(())
    }
}

/// Shared handle to a [`ClipboardBackend`].
pub type ClipboardBackendRef = Arc<dyn ClipboardBackend>;

type PasteObserverFn = Arc<dyn Fn(ClipboardData) + Send + Sync>;

struct ClipboardHubState {
    paste_observers: Vec<(u64, PasteObserverFn)>,
}

static PLATFORM_BACKEND: ServiceRegistry<dyn ClipboardBackend> = ServiceRegistry::new();
static NEXT_OBSERVER_ID: AtomicU64 = AtomicU64::new(1);
static CLIPBOARD_HUB: Mutex<ClipboardHubState> = Mutex::new(ClipboardHubState {
    paste_observers: Vec::new(),
});

fn lock_hub() -> std::sync::MutexGuard<'static, ClipboardHubState> {
    CLIPBOARD_HUB.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps a clipboard paste observer registered until dropped.
pub struct ClipboardObserver {
    id: u64,
}

impl Drop for ClipboardObserver {
    fn drop(&mut self) {
        lock_hub().paste_observers.retain(|(id, _)| *id != self.id);
    }
}

/// Installs the platform [`ClipboardBackend`].
pub fn set_platform_clipboard_service(backend: ClipboardBackendRef) {
    PLATFORM_BACKEND.set(backend);
}

/// Removes the installed platform [`ClipboardBackend`].
pub fn clear_platform_clipboard_service() {
    PLATFORM_BACKEND.clear();
}

/// Returns the active platform's [`ClipboardCapabilities`].
#[must_use]
pub fn clipboard_capabilities() -> ClipboardCapabilities {
    PLATFORM_BACKEND
        .get()
        .map_or_else(ClipboardCapabilities::default, |backend| {
            backend.capabilities()
        })
}

/// Whether this platform supports reading, writing, or observing rich clipboard payloads.
#[must_use]
pub fn rich_clipboard_supported() -> bool {
    let caps = clipboard_capabilities();
    caps.can_read_sync || caps.can_write_rich || caps.emits_paste_events
}

/// Reads the current rich contents of the OS clipboard synchronously.
pub fn read_clipboard() -> Result<ClipboardData, ClipboardError> {
    let Some(backend) = PLATFORM_BACKEND.get() else {
        return Err(ClipboardError::Unsupported);
    };
    let data = backend.read()?;
    if data.is_empty() {
        return Err(ClipboardError::Empty);
    }
    Ok(data)
}

/// Writes `data` to the OS clipboard.
pub fn write_clipboard(data: &ClipboardWriteData) -> Result<(), ClipboardError> {
    if data.is_empty() {
        return Err(ClipboardError::Empty);
    }
    let Some(backend) = PLATFORM_BACKEND.get() else {
        return Err(ClipboardError::Unsupported);
    };
    backend.write(data)
}

/// Triggers an asynchronous clipboard read whose payload is delivered to
/// [`rememberClipboardPastes`] and [`observe_clipboard_pastes`].
pub fn request_clipboard_paste() -> Result<(), ClipboardError> {
    let Some(backend) = PLATFORM_BACKEND.get() else {
        return Err(ClipboardError::Unsupported);
    };
    backend.request_paste()
}

/// Whether at least one observer is currently listening for clipboard paste events.
#[must_use]
pub fn has_clipboard_paste_observers() -> bool {
    !lock_hub().paste_observers.is_empty()
}

/// Publishes a rich clipboard paste payload from a platform host or asynchronous read.
///
/// Callable from any thread. A paste reaches only the observers registered at
/// that time so a later screen does not receive an earlier paste.
pub fn publish_clipboard_paste(data: ClipboardData) {
    if data.is_empty() {
        return;
    }
    let observers: Vec<PasteObserverFn> = lock_hub()
        .paste_observers
        .iter()
        .map(|(_, cb)| Arc::clone(cb))
        .collect();
    if let Some((last, rest)) = observers.split_last() {
        for observer in rest {
            observer(data.clone());
        }
        last(data);
    }
}

/// Registers an observer for host-delivered [`ClipboardData`] paste events.
pub fn observe_clipboard_pastes(
    observer: impl Fn(ClipboardData) + Send + Sync + 'static,
) -> ClipboardObserver {
    let id = NEXT_OBSERVER_ID.fetch_add(1, Ordering::Relaxed);
    let cb: PasteObserverFn = Arc::new(observer);
    lock_hub().paste_observers.push((id, cb));
    ClipboardObserver { id }
}

/// Collects host-delivered [`ClipboardData`] paste payloads scoped to the composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberClipboardPastes() -> EventStream<ClipboardData> {
    rememberEventStream((), |sender| {
        observe_clipboard_pastes(move |data| sender.send(data))
    })
}
