//! Read-only access to the device's system screenshot and screen-recording
//! library, without requiring USB debugging or a system file picker per file.
//!
//! Platforms: Android queries `MediaStore.Images` and `MediaStore.Video` in
//! builds whose build script declares `cranpose_capabilities::Use::media_captures(...)`
//! after the user grants the runtime media read permission. Every other
//! platform reports [`MediaCapturePermission::Unsupported`] until a backend is
//! registered with [`set_platform_media_captures`].

use std::sync::Arc;

use portable_atomic::{AtomicU64, Ordering};
use thiserror::Error;

use crate::registry::ServiceRegistry;

/// Whether the application may read the device's screenshot and video library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaCapturePermission {
    /// This platform or build has no media library capture backend.
    Unsupported,
    /// The application has not asked the user yet.
    NotAsked,
    /// The user granted read access to media captures.
    Granted,
    /// The user refused the last permission prompt and may be asked again.
    Denied,
    /// The user blocked the permission; only system settings can grant it now.
    Blocked,
}

/// Whether a library item is an image screenshot or a recorded video.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaCaptureKind {
    /// A still screenshot image.
    Screenshot,
    /// A recorded video file.
    Video,
}

/// Metadata for one completed screenshot or video entry in the device's media
/// library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaCaptureEntry {
    /// Platform-stable identifier used to read bytes with
    /// [`read_media_capture_chunk`].
    pub id: String,
    /// Whether this entry is a screenshot or a video.
    pub kind: MediaCaptureKind,
    /// Display filename, such as `capture-20261203.mp4`.
    pub name: String,
    /// Platform-reported relative folder path, such as `Pictures/Screenshots/`.
    pub relative_path: String,
    /// Reported file size in bytes.
    pub size_bytes: u64,
    /// Last modification timestamp in whole seconds since the Unix epoch.
    pub modified_secs: u64,
}

/// Error returned while listing or reading device media captures.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum MediaCaptureError {
    /// This platform or build has no media captures backend.
    #[error("media library capture sync is not supported on this platform")]
    Unsupported,
    /// The runtime media read permission has not been granted.
    #[error("media read permission has not been granted")]
    PermissionDenied,
    /// The requested capture entry no longer exists.
    #[error("media capture entry was not found")]
    NotFound,
    /// The platform failed while querying or reading the entry.
    #[error("media capture read failed: {0}")]
    Io(String),
}

/// Platform backend behind [`media_captures_permission`],
/// [`list_media_captures`] and [`read_media_capture_chunk`].
pub trait MediaCaptures: Send + Sync {
    /// Returns the current [`MediaCapturePermission`].
    fn permission(&self) -> MediaCapturePermission;
    /// Prompts the user for read access to screenshots and videos.
    fn request_permission(&self);
    /// Opens the application's system settings screen so a blocked permission
    /// can be enabled.
    fn open_settings(&self);
    /// Lists completed screenshot and video entries modified at or after
    /// `since_secs` (Unix epoch seconds).
    fn list_since(&self, since_secs: u64) -> Result<Vec<MediaCaptureEntry>, MediaCaptureError>;
    /// Reads up to `max_bytes` starting at `offset` from entry `id`. Returns an
    /// empty `Vec` at end of file.
    fn read_chunk(
        &self,
        id: &str,
        kind: MediaCaptureKind,
        offset: u64,
        max_bytes: usize,
    ) -> Result<Vec<u8>, MediaCaptureError>;
}

/// Shared handle to a [`MediaCaptures`] backend.
pub type MediaCapturesRef = Arc<dyn MediaCaptures>;

static PLATFORM_MEDIA_CAPTURES: ServiceRegistry<dyn MediaCaptures> =
    ServiceRegistry::declared("Use::media_captures(\"...\")");
static PERMISSION_CHANGES: AtomicU64 = AtomicU64::new(0);

/// Installs the platform [`MediaCaptures`] backend.
pub fn set_platform_media_captures(captures: MediaCapturesRef) {
    PLATFORM_MEDIA_CAPTURES.set(captures);
    PERMISSION_CHANGES.fetch_add(1, Ordering::AcqRel);
}

/// Removes the installed platform [`MediaCaptures`] backend.
pub fn clear_platform_media_captures() {
    PLATFORM_MEDIA_CAPTURES.clear();
    PERMISSION_CHANGES.fetch_add(1, Ordering::AcqRel);
}

/// Returns the current [`MediaCapturePermission`].
pub fn media_captures_permission() -> MediaCapturePermission {
    match PLATFORM_MEDIA_CAPTURES.get() {
        Some(backend) => backend.permission(),
        None => MediaCapturePermission::Unsupported,
    }
}

/// Monotonic counter incremented whenever media capture permission changes.
pub fn media_captures_permission_changes() -> u64 {
    PERMISSION_CHANGES.load(Ordering::Acquire)
}

/// Requests runtime permission to read device screenshots and videos.
pub fn request_media_captures_permission() {
    if let Some(backend) = PLATFORM_MEDIA_CAPTURES.get() {
        backend.request_permission();
    }
}

/// Opens system settings for this application so a blocked permission can be
/// changed.
pub fn open_media_captures_settings() {
    if let Some(backend) = PLATFORM_MEDIA_CAPTURES.get() {
        backend.open_settings();
    }
}

/// Lists completed device screenshot and video captures modified at or after
/// `since_secs` (Unix epoch seconds).
pub fn list_media_captures(since_secs: u64) -> Result<Vec<MediaCaptureEntry>, MediaCaptureError> {
    let backend = PLATFORM_MEDIA_CAPTURES
        .get()
        .ok_or(MediaCaptureError::Unsupported)?;
    backend.list_since(since_secs)
}

/// Reads up to `max_bytes` starting at `offset` from capture entry `id`.
pub fn read_media_capture_chunk(
    id: &str,
    kind: MediaCaptureKind,
    offset: u64,
    max_bytes: usize,
) -> Result<Vec<u8>, MediaCaptureError> {
    let backend = PLATFORM_MEDIA_CAPTURES
        .get()
        .ok_or(MediaCaptureError::Unsupported)?;
    backend.read_chunk(id, kind, offset, max_bytes)
}

/// Notifies observers that the runtime media capture permission changed.
pub fn publish_media_captures_permission() {
    PERMISSION_CHANGES.fetch_add(1, Ordering::AcqRel);
}
