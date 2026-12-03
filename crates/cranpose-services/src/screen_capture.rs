//! Consent-gated screen and view capture: one-shot PNG screenshots and MP4
//! video recordings driven by the platform's screen-sharing service.
//!
//! Platforms: Android uses `MediaProjection` backed by a foreground service of
//! type `mediaProjection` in builds whose build script declares
//! `cranpose_capabilities::Use::screen_capture()`. Every other platform reports
//! unsupported (`screen_capture_supported()` is `false`) until a platform
//! backend is registered with [`set_platform_screen_capture`].

use std::{
    mem,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use portable_atomic::{AtomicU64, Ordering};
use thiserror::Error;

use crate::registry::ServiceRegistry;

// Maximum number of unread capture events retained in the inbox.
const MAX_PENDING_EVENTS: usize = 32;

/// Which capture artifact a screen capture operation produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScreenCaptureKind {
    /// A single PNG screenshot of the captured view.
    Screenshot,
    /// An MP4 video recording of the captured view.
    Video,
}

/// Live state of the platform screen capture session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScreenCaptureState {
    /// No capture is running or waiting on user consent.
    #[default]
    Idle,
    /// Waiting for the user to approve the system screen-capture prompt.
    RequestingPermission,
    /// Capturing a single screenshot frame.
    CapturingScreenshot,
    /// Recording video into a temporary file.
    Recording,
    /// Stopping the recorder and finalizing the MP4 container.
    Finalizing,
}

/// Parameters for a screen capture screenshot or video recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScreenCaptureConfig {
    /// Target capture width in pixels.
    pub width: u32,
    /// Target capture height in pixels.
    pub height: u32,
    /// Target video frame rate in frames per second.
    pub fps: u32,
    /// Target video bitrate in bits per second.
    pub bitrate_bps: u32,
    /// Whether the platform should capture playback audio when supported.
    pub capture_audio: bool,
}

impl Default for ScreenCaptureConfig {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_bps: 12_000_000,
            capture_audio: true,
        }
    }
}

/// Error returned when starting or stopping a screen capture fails synchronously.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ScreenCaptureError {
    /// This platform or build has no screen capture backend.
    #[error("screen capture is not supported on this platform")]
    Unsupported,
    /// Another capture or permission request is already in progress.
    #[error("a screen capture operation is already in progress")]
    Busy,
    /// Stopping was requested while no video recording was running.
    #[error("no screen capture recording is running")]
    NotRecording,
    /// The platform rejected or failed to start the capture.
    #[error("screen capture failed: {0}")]
    Failed(String),
}

/// Asynchronous outcome emitted by the platform screen capture backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenCaptureEvent {
    /// The capture session transitioned to a new [`ScreenCaptureState`].
    StateChanged(ScreenCaptureState),
    /// A screenshot finished writing to a temporary PNG file at `path`.
    ScreenshotReady {
        /// Path to the captured PNG file in the application's cache directory.
        path: String,
    },
    /// A video recording finished writing to a temporary MP4 file at `path`.
    RecordingReady {
        /// Path to the recorded MP4 file in the application's cache directory.
        path: String,
        /// Monotonic device timestamp (nanoseconds) when recording began.
        started_at_ns: u64,
        /// Recorded duration in milliseconds.
        duration_ms: u64,
    },
    /// The screenshot or video recording failed or was cancelled by the user.
    Failed {
        /// Which operation failed.
        kind: ScreenCaptureKind,
        /// Human-readable reason for the failure or cancellation.
        reason: String,
    },
}

/// Platform backend behind [`take_screen_capture_screenshot`],
/// [`start_screen_capture_recording`] and [`stop_screen_capture_recording`].
pub trait ScreenCapture: Send + Sync {
    /// Returns the backend's current [`ScreenCaptureState`].
    fn state(&self) -> ScreenCaptureState;
    /// Requests consent if needed and captures one PNG screenshot.
    fn take_screenshot(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError>;
    /// Requests consent if needed and begins recording an MP4 video.
    fn start_recording(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError>;
    /// Stops an active video recording and finalizes its MP4 file.
    fn stop_recording(&self) -> Result<(), ScreenCaptureError>;
}

/// Shared handle to a [`ScreenCapture`] backend.
pub type ScreenCaptureRef = Arc<dyn ScreenCapture>;

static PLATFORM_SCREEN_CAPTURE: ServiceRegistry<dyn ScreenCapture> = ServiceRegistry::new();
static SCREEN_CAPTURE_STATE: OnceLock<Mutex<ScreenCaptureState>> = OnceLock::new();
static SCREEN_CAPTURE_EVENTS: OnceLock<Mutex<Vec<ScreenCaptureEvent>>> = OnceLock::new();
static SCREEN_CAPTURE_CHANGES: AtomicU64 = AtomicU64::new(0);

fn state_slot() -> &'static Mutex<ScreenCaptureState> {
    SCREEN_CAPTURE_STATE.get_or_init(|| Mutex::new(ScreenCaptureState::Idle))
}

fn event_queue() -> &'static Mutex<Vec<ScreenCaptureEvent>> {
    SCREEN_CAPTURE_EVENTS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Installs the platform [`ScreenCapture`] backend.
pub fn set_platform_screen_capture(capture: ScreenCaptureRef) {
    PLATFORM_SCREEN_CAPTURE.set(capture);
    *state_slot().lock().unwrap_or_else(PoisonError::into_inner) = ScreenCaptureState::Idle;
    SCREEN_CAPTURE_CHANGES.fetch_add(1, Ordering::AcqRel);
}

/// Removes the installed platform [`ScreenCapture`] backend.
pub fn clear_platform_screen_capture() {
    PLATFORM_SCREEN_CAPTURE.clear();
    *state_slot().lock().unwrap_or_else(PoisonError::into_inner) = ScreenCaptureState::Idle;
    event_queue()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    SCREEN_CAPTURE_CHANGES.fetch_add(1, Ordering::AcqRel);
}

/// Whether this platform and build carry a screen capture backend.
pub fn screen_capture_supported() -> bool {
    PLATFORM_SCREEN_CAPTURE.get().is_some()
}

/// Current [`ScreenCaptureState`] of the screen capture backend.
pub fn screen_capture_state() -> ScreenCaptureState {
    match PLATFORM_SCREEN_CAPTURE.get() {
        Some(backend) => backend.state(),
        None => ScreenCaptureState::Idle,
    }
}

/// Monotonic counter incremented on every published [`ScreenCaptureEvent`].
pub fn screen_capture_changes() -> u64 {
    SCREEN_CAPTURE_CHANGES.load(Ordering::Acquire)
}

/// Requests a single screenshot through the platform screen capture backend.
pub fn take_screen_capture_screenshot(
    config: ScreenCaptureConfig,
) -> Result<(), ScreenCaptureError> {
    let backend = PLATFORM_SCREEN_CAPTURE
        .get()
        .ok_or(ScreenCaptureError::Unsupported)?;
    backend.take_screenshot(config)
}

/// Starts recording video through the platform screen capture backend.
pub fn start_screen_capture_recording(
    config: ScreenCaptureConfig,
) -> Result<(), ScreenCaptureError> {
    let backend = PLATFORM_SCREEN_CAPTURE
        .get()
        .ok_or(ScreenCaptureError::Unsupported)?;
    backend.start_recording(config)
}

/// Stops an active screen capture recording.
pub fn stop_screen_capture_recording() -> Result<(), ScreenCaptureError> {
    let backend = PLATFORM_SCREEN_CAPTURE
        .get()
        .ok_or(ScreenCaptureError::Unsupported)?;
    backend.stop_recording()
}

/// Drains all pending [`ScreenCaptureEvent`] notifications in arrival order.
pub fn drain_screen_capture_events() -> Vec<ScreenCaptureEvent> {
    let mut queue = event_queue().lock().unwrap_or_else(PoisonError::into_inner);
    mem::take(&mut *queue)
}

/// Publishes an event from the platform screen capture backend.
pub fn publish_screen_capture_event(event: ScreenCaptureEvent) {
    if let ScreenCaptureEvent::StateChanged(next) = &event {
        *state_slot().lock().unwrap_or_else(PoisonError::into_inner) = *next;
    } else if matches!(
        &event,
        ScreenCaptureEvent::ScreenshotReady { .. }
            | ScreenCaptureEvent::RecordingReady { .. }
            | ScreenCaptureEvent::Failed { .. }
    ) {
        *state_slot().lock().unwrap_or_else(PoisonError::into_inner) = ScreenCaptureState::Idle;
    }
    let mut queue = event_queue().lock().unwrap_or_else(PoisonError::into_inner);
    if queue.len() >= MAX_PENDING_EVENTS {
        queue.remove(0);
    }
    queue.push(event);
    drop(queue);
    SCREEN_CAPTURE_CHANGES.fetch_add(1, Ordering::AcqRel);
}
