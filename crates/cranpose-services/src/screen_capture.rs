//! Consent-gated screen and view capture: one-shot PNG screenshots, MP4 video
//! recordings, and live [`ScreenFrame`] streaming driven by the platform's
//! screen-sharing service.
//!
//! Platforms: Android uses `MediaProjection` backed by a foreground service of
//! type `mediaProjection` in builds whose build script declares
//! `cranpose_capabilities::Use::screen_capture()`. macOS 14 and later capture
//! screenshots and live frames through ScreenCaptureKit in builds with
//! `cranpose`'s `screen-capture-desktop` feature. With the same feature Linux
//! captures screenshots and live frames from the X server (or one-shot
//! screenshots under Wayland through the desktop portal), and Windows captures
//! screenshots and live frames through GDI. On each of them the application's
//! own windows stay in the picture. Every other platform reports unsupported
//! (`screen_capture_supported()` is `false`) until a platform backend is
//! registered with [`set_platform_screen_capture`].

use std::{
    mem,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use cranpose_core::{EventSender, EventStream, ProcessIds};
use portable_atomic::{AtomicU64, Ordering};
use thiserror::Error;

use crate::{
    camera::{FrameFormat, nv12_to_rgba8, rgb8_to_rgba8},
    registry::ServiceRegistry,
    screens::ScreenId,
};

// Maximum number of unread capture events retained in the inbox.
const MAX_PENDING_EVENTS: usize = 32;

/// Which capture artifact a screen capture operation produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScreenCaptureKind {
    /// A single PNG screenshot of the captured view.
    Screenshot,
    /// An MP4 video recording of the captured view.
    Video,
    /// A live stream of [`ScreenFrame`] frames.
    Stream,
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
    /// Streaming live screen frames to [`rememberScreenFrames`] and [`latest_screen_frame`].
    Streaming,
}

/// Parameters for a screen capture screenshot, video recording, or live stream.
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
    /// The display to capture, one of [`crate::screens()`]; `None` captures
    /// the main display. Android has one display and ignores it.
    pub screen: Option<ScreenId>,
}

impl Default for ScreenCaptureConfig {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_bps: 12_000_000,
            capture_audio: true,
            screen: None,
        }
    }
}

/// One live frame produced while a screen capture stream is active.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenFrame {
    /// Width of the frame in pixels.
    pub width: u32,
    /// Height of the frame in pixels.
    pub height: u32,
    /// How the pixels in `bytes` are laid out.
    pub format: FrameFormat,
    /// Monotonic sequence number within the stream.
    pub sequence: u64,
    /// Monotonic capture timestamp in nanoseconds, or `0` when unknown.
    pub timestamp_ns: u64,
    /// Pixel payload in [`format`](Self::format).
    pub bytes: Vec<u8>,
}

impl ScreenFrame {
    /// Constructs a validated screen frame, returning `None` if `bytes` does
    /// not match the exact length required by `(width, height, format)`.
    pub fn new(
        width: u32,
        height: u32,
        format: FrameFormat,
        sequence: u64,
        timestamp_ns: u64,
        bytes: Vec<u8>,
    ) -> Option<Self> {
        if width == 0 || height == 0 || format.byte_len(width, height)? != bytes.len() {
            return None;
        }
        Some(Self {
            width,
            height,
            format,
            sequence,
            timestamp_ns,
            bytes,
        })
    }

    /// Returns the frame pixels as tightly packed RGBA8.
    pub fn to_rgba8(&self) -> Vec<u8> {
        match self.format {
            FrameFormat::Rgba8 => self.bytes.clone(),
            FrameFormat::Rgb8 => rgb8_to_rgba8(&self.bytes),
            FrameFormat::Nv12 => nv12_to_rgba8(self.width, self.height, &self.bytes),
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
    /// Stopping a live stream was requested while no stream was running.
    #[error("no screen capture stream is running")]
    NotStreaming,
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
    /// The screenshot, video recording, or live stream failed or was cancelled.
    Failed {
        /// Which operation failed.
        kind: ScreenCaptureKind,
        /// Human-readable reason for the failure or cancellation.
        reason: String,
    },
}

/// Platform backend behind [`take_screen_capture_screenshot`],
/// [`start_screen_capture_recording`], [`stop_screen_capture_recording`],
/// [`start_screen_capture_stream`], and [`stop_screen_capture_stream`].
pub trait ScreenCapture: Send + Sync {
    /// Returns the backend's current [`ScreenCaptureState`].
    fn state(&self) -> ScreenCaptureState;
    /// Requests consent if needed and captures one PNG screenshot.
    fn take_screenshot(&self, config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError>;
    /// Requests consent if needed and begins recording an MP4 video.
    fn start_recording(&self, _config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        Err(ScreenCaptureError::Unsupported)
    }
    /// Stops an active video recording and finalizes its MP4 file.
    fn stop_recording(&self) -> Result<(), ScreenCaptureError> {
        Err(ScreenCaptureError::NotRecording)
    }
    /// Whether this backend supports live [`ScreenFrame`] streaming.
    fn supports_stream(&self) -> bool {
        false
    }
    /// Requests consent if needed and starts streaming live [`ScreenFrame`]s.
    fn start_stream(&self, _config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
        Err(ScreenCaptureError::Unsupported)
    }
    /// Stops an active live screen stream.
    fn stop_stream(&self) -> Result<(), ScreenCaptureError> {
        Err(ScreenCaptureError::NotStreaming)
    }
}

/// Shared handle to a [`ScreenCapture`] backend.
pub type ScreenCaptureRef = Arc<dyn ScreenCapture>;

static PLATFORM_SCREEN_CAPTURE: ServiceRegistry<dyn ScreenCapture> =
    ServiceRegistry::declared("Use::screen_capture()");
static SCREEN_CAPTURE_STATE: OnceLock<Mutex<ScreenCaptureState>> = OnceLock::new();
static SCREEN_CAPTURE_EVENTS: OnceLock<Mutex<Vec<ScreenCaptureEvent>>> = OnceLock::new();
static SCREEN_CAPTURE_CHANGES: AtomicU64 = AtomicU64::new(0);
static SCREEN_CAPTURE_SUBSCRIBERS: Mutex<Vec<(u64, EventSender<ScreenCaptureEvent>)>> =
    Mutex::new(Vec::new());
type FrameCallback = Arc<dyn Fn(Arc<ScreenFrame>) + Send + Sync>;
type FrameListeners = Vec<(u64, FrameCallback)>;
static SCREEN_FRAME_SUBSCRIBERS: std::sync::LazyLock<Mutex<Arc<FrameListeners>>> =
    std::sync::LazyLock::new(|| Mutex::new(Arc::default()));
static LATEST_SCREEN_FRAME: OnceLock<Mutex<Option<Arc<ScreenFrame>>>> = OnceLock::new();
static NEXT_SUBSCRIBER: ProcessIds = ProcessIds::starting_at(1);

fn state_slot() -> &'static Mutex<ScreenCaptureState> {
    SCREEN_CAPTURE_STATE.get_or_init(|| Mutex::new(ScreenCaptureState::Idle))
}

fn event_queue() -> &'static Mutex<Vec<ScreenCaptureEvent>> {
    SCREEN_CAPTURE_EVENTS.get_or_init(|| Mutex::new(Vec::new()))
}

fn frame_slot() -> &'static Mutex<Option<Arc<ScreenFrame>>> {
    LATEST_SCREEN_FRAME.get_or_init(|| Mutex::new(None))
}

/// Installs the platform [`ScreenCapture`] backend.
pub fn set_platform_screen_capture(capture: ScreenCaptureRef) {
    PLATFORM_SCREEN_CAPTURE.set(capture);
    *state_slot().lock().unwrap_or_else(PoisonError::into_inner) = ScreenCaptureState::Idle;
    *frame_slot().lock().unwrap_or_else(PoisonError::into_inner) = None;
    SCREEN_CAPTURE_CHANGES.fetch_add(1, Ordering::AcqRel);
}

/// Removes the installed platform [`ScreenCapture`] backend.
pub fn clear_platform_screen_capture() {
    PLATFORM_SCREEN_CAPTURE.clear();
    *state_slot().lock().unwrap_or_else(PoisonError::into_inner) = ScreenCaptureState::Idle;
    *frame_slot().lock().unwrap_or_else(PoisonError::into_inner) = None;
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

/// Whether the active screen capture backend supports live [`ScreenFrame`] streaming.
pub fn screen_capture_stream_supported() -> bool {
    PLATFORM_SCREEN_CAPTURE
        .get()
        .is_some_and(|backend| backend.supports_stream())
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
/// The picture holds every window the display shows, the application's own
/// included; an application that wants one of its windows out hides it
/// before the request.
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

/// Starts streaming live [`ScreenFrame`]s through the platform screen capture
/// backend. Frames arrive via [`latest_screen_frame`] and
/// [`rememberScreenFrames`].
pub fn start_screen_capture_stream(config: ScreenCaptureConfig) -> Result<(), ScreenCaptureError> {
    let backend = PLATFORM_SCREEN_CAPTURE
        .get()
        .ok_or(ScreenCaptureError::Unsupported)?;
    if !backend.supports_stream() {
        return Err(ScreenCaptureError::Unsupported);
    }
    backend.start_stream(config)
}

/// Stops an active live screen capture stream and clears the latest cached frame.
pub fn stop_screen_capture_stream() -> Result<(), ScreenCaptureError> {
    let backend = PLATFORM_SCREEN_CAPTURE
        .get()
        .ok_or(ScreenCaptureError::Unsupported)?;
    let result = backend.stop_stream();
    if result.is_ok() {
        clear_screen_frame();
    }
    result
}

/// Returns the most recently published live [`ScreenFrame`], if a stream is active.
pub fn latest_screen_frame() -> Option<Arc<ScreenFrame>> {
    frame_slot()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Publishes a live [`ScreenFrame`] from the platform screen capture backend
/// (or a host test harness) to [`latest_screen_frame`] and all active
/// [`rememberScreenFrames`] subscribers.
pub fn publish_screen_frame(frame: ScreenFrame) {
    let shared = Arc::new(frame);
    *frame_slot().lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&shared));
    let listeners = Arc::clone(
        &SCREEN_FRAME_SUBSCRIBERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
    );
    for (_, notify) in listeners.iter() {
        notify(Arc::clone(&shared));
    }
}

/// Clears the latest cached live [`ScreenFrame`].
pub fn clear_screen_frame() {
    *frame_slot().lock().unwrap_or_else(PoisonError::into_inner) = None;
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
        if *next == ScreenCaptureState::Idle {
            clear_screen_frame();
        }
    } else if matches!(
        &event,
        ScreenCaptureEvent::ScreenshotReady { .. }
            | ScreenCaptureEvent::RecordingReady { .. }
            | ScreenCaptureEvent::Failed { .. }
    ) {
        *state_slot().lock().unwrap_or_else(PoisonError::into_inner) = ScreenCaptureState::Idle;
        clear_screen_frame();
    }
    let senders: Vec<EventSender<ScreenCaptureEvent>> = SCREEN_CAPTURE_SUBSCRIBERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|(_, sender)| sender.clone())
        .collect();
    for sender in senders {
        sender.send(event.clone());
    }
    let mut queue = event_queue().lock().unwrap_or_else(PoisonError::into_inner);
    if queue.len() >= MAX_PENDING_EVENTS {
        queue.remove(0);
    }
    queue.push(event);
    drop(queue);
    SCREEN_CAPTURE_CHANGES.fetch_add(1, Ordering::AcqRel);
}

/// Remembers a stream of the [`ScreenCaptureEvent`]s published while the
/// calling composable is in the composition. A screenshot finishes on the
/// platform's own thread; the stream hands its event to the composition and
/// wakes an application that has gone idle. Collect it with
/// [`cranpose_core::CollectEvents`].
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberScreenCaptureEvents() -> EventStream<ScreenCaptureEvent> {
    cranpose_core::rememberEventStream((), |sender| {
        let id = NEXT_SUBSCRIBER.next();
        SCREEN_CAPTURE_SUBSCRIBERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((id, sender));
        EventSubscription(id)
    })
}

/// Registers a callback for future frames without a composition. The capture
/// thread invokes the callback after updating [`latest_screen_frame`]. Forward
/// heavy work to the consumer. Dropping the observer removes the registration.
/// A callback already in flight may still finish.
#[must_use]
pub fn observe_screen_frames(
    observer: impl Fn(Arc<ScreenFrame>) + Send + Sync + 'static,
) -> ScreenFrameObserver {
    let id = NEXT_SUBSCRIBER.next();
    let mut listeners = SCREEN_FRAME_SUBSCRIBERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    Arc::make_mut(&mut listeners).push((id, Arc::new(observer)));
    ScreenFrameObserver(id)
}

/// Remembers a stream of live [`ScreenFrame`]s produced while a screen capture
/// stream is active. Collect it with [`cranpose_core::CollectEvents`], or read
/// [`latest_screen_frame`] inside an encoder/preview loop to skip intermediate
/// frames without waking composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberScreenFrames() -> EventStream<Arc<ScreenFrame>> {
    cranpose_core::rememberEventStream((), |sender| {
        observe_screen_frames(move |frame| {
            sender.send(frame);
        })
    })
}

struct EventSubscription(u64);

impl Drop for EventSubscription {
    fn drop(&mut self) {
        SCREEN_CAPTURE_SUBSCRIBERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|(id, _)| *id != self.0);
    }
}

/// Keeps a screen frame callback registered until drop.
pub struct ScreenFrameObserver(u64);

impl Drop for ScreenFrameObserver {
    fn drop(&mut self) {
        let mut listeners = SCREEN_FRAME_SUBSCRIBERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = listeners.iter().position(|(id, _)| *id == self.0) {
            let removed = Arc::make_mut(&mut listeners).remove(index);
            drop(listeners);
            drop(removed);
        }
    }
}

#[cfg(test)]
#[path = "tests/screen_capture_tests.rs"]
mod tests;
