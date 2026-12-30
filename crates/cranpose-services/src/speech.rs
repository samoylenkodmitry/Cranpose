//! Cross-platform speech-to-text dictation via the operating system's speech
//! recognizer.
//!
//! Bridges apps to native speech recognition without platform `#[cfg]` code:
//! - iOS and macOS: Apple `Speech` (`SFSpeechRecognizer`,
//!   `SFSpeechAudioBufferRecognitionRequest`, `AVAudioEngine`), enabled with
//!   `Use::speech_recognition(...)` and `cranpose`'s `speech` feature.
//! - Android: `android.speech.SpeechRecognizer` (preferring on-device
//!   recognition on Android 12+ when requested), enabled with
//!   `Use::speech_recognition(...)`.
//! - Windows: WinRT `Windows.Media.SpeechRecognition.SpeechRecognizer`
//!   continuous recognition session, enabled with `cranpose`'s `speech` feature.
//! - Web: browser `SpeechRecognition` / `webkitSpeechRecognition` API, adopted
//!   lazily on first call.
//! - Linux, watchOS, CranOS, and builds without the capability: reports
//!   [`SpeechAvailability::Unsupported`] and returns
//!   [`SpeechError::Unsupported`] cleanly.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use cranpose_core::{EventStream, rememberEventStream};
use portable_atomic::{AtomicU64, Ordering};
use thiserror::Error;

use crate::registry::ServiceRegistry;

const MAX_PENDING_EVENTS: usize = 32;

/// Whether the current device and build can run speech recognition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpeechAvailability {
    /// No speech recognition backend is available on this platform or build.
    #[default]
    Unsupported,
    /// Speech recognition is supported, but the platform has not granted
    /// microphone or speech-recognition permission yet.
    PermissionRequired,
    /// Speech recognition is ready to start immediately.
    Available,
}

impl SpeechAvailability {
    /// Returns `true` when recognition can start without first prompting for
    /// permission.
    #[must_use]
    pub const fn is_available(self) -> bool {
        matches!(self, Self::Available)
    }

    /// Returns `true` when this device supports speech recognition (even if
    /// permission has not been granted yet).
    #[must_use]
    pub const fn is_supported(self) -> bool {
        !matches!(self, Self::Unsupported)
    }
}

/// Whether live intermediate transcripts should be emitted while the user is
/// still speaking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpeechPartialMode {
    /// Emit [`SpeechEvent::PartialTranscript`] updates as hypotheses refine.
    #[default]
    Enabled,
    /// Emit only [`SpeechEvent::FinalTranscript`] once recognition finishes.
    FinalOnly,
}

impl SpeechPartialMode {
    /// Returns `true` when intermediate partial transcripts are requested.
    #[must_use]
    pub const fn reports_partial(self) -> bool {
        matches!(self, Self::Enabled)
    }
}

/// Preference for on-device speech recognition versus cloud-assisted models.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpeechOnDevicePreference {
    /// Prefer on-device recognition when installed, falling back to cloud
    /// recognition if unavailable for the locale.
    #[default]
    PreferOnDevice,
    /// Allow cloud-assisted recognition without preferring offline models.
    AllowCloud,
    /// Require strictly on-device recognition and fail if no offline model is
    /// available for the requested locale.
    RequireOnDevice,
}

/// Configuration for one speech recognition session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpeechRequest {
    /// Optional BCP-47 locale tag (such as `"en-US"` or `"ru-RU"`). When
    /// `None`, the operating system's current dictation locale is used.
    pub locale: Option<String>,
    /// Whether live partial hypotheses should be streamed while speaking.
    pub partial_results: SpeechPartialMode,
    /// Preference for on-device versus cloud recognition.
    pub on_device: SpeechOnDevicePreference,
    /// Optional short prompt hint displayed on platforms that present a native
    /// dictation prompt.
    pub prompt: Option<String>,
}

impl SpeechRequest {
    /// Creates a speech request using the device locale, streaming partial
    /// transcripts, and preferring on-device recognition.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the BCP-47 recognition locale tag (empty values clear the override).
    #[must_use]
    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        let value = locale.into();
        let trimmed = value.trim();
        self.locale = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        self
    }

    /// Configures whether intermediate partial transcripts are emitted.
    #[must_use]
    pub const fn with_partial_results(mut self, mode: SpeechPartialMode) -> Self {
        self.partial_results = mode;
        self
    }

    /// Configures on-device versus cloud recognition preference.
    #[must_use]
    pub const fn with_on_device(mut self, preference: SpeechOnDevicePreference) -> Self {
        self.on_device = preference;
        self
    }

    /// Sets an optional prompt hint for platforms that render a dictation
    /// prompt.
    #[must_use]
    pub fn with_prompt(mut self, prompt: impl Into<String>) -> Self {
        let value = prompt.into();
        let trimmed = value.trim();
        self.prompt = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        self
    }
}

/// Failure returned when starting, stopping, or running speech recognition.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SpeechError {
    /// Speech recognition is not available on this platform, locale, or build.
    #[error("speech recognition is not supported on this platform")]
    Unsupported,
    /// Microphone or speech-recognition permission was denied or restricted.
    #[error("speech recognition permission was denied")]
    PermissionDenied,
    /// Another recognition session is already active.
    #[error("speech recognition is already active")]
    Busy,
    /// The recognizer timed out without detecting spoken speech.
    #[error("no speech was detected")]
    NoSpeech,
    /// Recognition required a network connection that failed or was offline.
    #[error("speech recognition network error")]
    Network,
    /// Audio capture from the microphone failed.
    #[error("speech recognition audio input error")]
    Audio,
    /// Platform recognizer reported an error.
    #[error("speech recognition failed: {0}")]
    Failed(String),
}

/// Event emitted during a speech recognition session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechEvent {
    /// Microphone capture and recognition started; the user may speak.
    Started,
    /// Live intermediate hypothesis while the user is still speaking.
    PartialTranscript(String),
    /// Recognized text segment committed by the recognizer.
    FinalTranscript(String),
    /// Recognition session stopped and released the microphone.
    Ended,
    /// Recognition encountered an error.
    Error(SpeechError),
}

/// Platform backend implementing OS speech recognition.
pub trait SpeechBackend: Send + Sync {
    /// Reports whether recognition is supported and authorized without
    /// presenting UI.
    fn availability(&self) -> SpeechAvailability;

    /// Begins listening for speech using `request`, delivering events via
    /// [`publish_speech_event`].
    fn start(&self, request: &SpeechRequest) -> Result<(), SpeechError>;

    /// Finishes audio capture gracefully so the recognizer can emit any final
    /// transcript before [`SpeechEvent::Ended`].
    fn stop(&self) -> Result<(), SpeechError>;

    /// Aborts the active session immediately and discards pending audio.
    fn cancel(&self);
}

/// Shared handle to the active platform speech recognition backend.
pub type SpeechBackendRef = Arc<dyn SpeechBackend>;

type EventObserverFn = Arc<dyn Fn(SpeechEvent) + Send + Sync>;

#[derive(Default)]
struct SpeechHub {
    observers: Vec<(u64, EventObserverFn)>,
    pending_events: Vec<SpeechEvent>,
}

static PLATFORM: ServiceRegistry<dyn SpeechBackend> =
    ServiceRegistry::declared("Use::speech_recognition(...)");
static SPEECH_HUB: OnceLock<Mutex<SpeechHub>> = OnceLock::new();
static NEXT_OBSERVER_ID: AtomicU64 = AtomicU64::new(1);

fn lock_hub() -> std::sync::MutexGuard<'static, SpeechHub> {
    SPEECH_HUB
        .get_or_init(|| Mutex::new(SpeechHub::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn backend() -> Option<SpeechBackendRef> {
    #[cfg(all(target_arch = "wasm32", feature = "web-services"))]
    PLATFORM.adopt(crate::web::speech::backend);
    PLATFORM.get()
}

/// Guard keeping a [`SpeechEvent`] observer registered until dropped.
pub struct SpeechObserver {
    id: u64,
}

impl Drop for SpeechObserver {
    fn drop(&mut self) {
        lock_hub().observers.retain(|(id, _)| *id != self.id);
    }
}

/// Installs or clears the platform speech recognition backend.
pub fn set_platform_speech(backend: Option<SpeechBackendRef>) {
    match backend {
        Some(backend) => PLATFORM.set(backend),
        None => {
            PLATFORM.clear();
            lock_hub().pending_events.clear();
        }
    }
}

/// Removes the installed platform speech recognition backend and clears any
/// buffered events.
pub fn clear_platform_speech() {
    set_platform_speech(None);
}

/// Reports whether speech recognition is available on this device and build.
/// Never prompts for permission.
#[must_use]
pub fn speech_availability() -> SpeechAvailability {
    backend().map_or(SpeechAvailability::Unsupported, |backend| {
        backend.availability()
    })
}

/// Returns `true` when speech recognition is supported on this platform (even
/// if permission has not been granted yet).
#[must_use]
pub fn speech_supported() -> bool {
    speech_availability().is_supported()
}

/// Starts a speech recognition session using `request`.
///
/// Recognized transcripts and lifecycle transitions arrive through
/// [`observe_speech_events`] and [`rememberSpeechEvents`].
pub fn start_speech_recognition(request: &SpeechRequest) -> Result<(), SpeechError> {
    let backend = backend().ok_or(SpeechError::Unsupported)?;
    backend.start(request)
}

/// Finishes audio capture gracefully so the recognizer can emit a final
/// transcript before [`SpeechEvent::Ended`].
pub fn stop_speech_recognition() -> Result<(), SpeechError> {
    let backend = backend().ok_or(SpeechError::Unsupported)?;
    backend.stop()
}

/// Aborts any active speech recognition session immediately.
pub fn cancel_speech_recognition() {
    if let Some(backend) = backend() {
        backend.cancel();
    }
}

/// Publishes a [`SpeechEvent`] from the active platform backend or a test
/// fixture to all registered observers, buffering briefly if none is attached
/// yet.
pub fn publish_speech_event(event: SpeechEvent) {
    let observers: Vec<EventObserverFn> = {
        let mut hub = lock_hub();
        if hub.observers.is_empty() {
            if hub.pending_events.len() >= MAX_PENDING_EVENTS {
                hub.pending_events.remove(0);
            }
            hub.pending_events.push(event);
            return;
        }
        hub.observers.iter().map(|(_, cb)| Arc::clone(cb)).collect()
    };
    for observer in observers {
        observer(event.clone());
    }
}

/// Drains any buffered [`SpeechEvent`]s published while no observer was
/// attached.
#[must_use]
pub fn drain_speech_events() -> Vec<SpeechEvent> {
    std::mem::take(&mut lock_hub().pending_events)
}

/// Registers an observer for [`SpeechEvent`] updates from the active speech
/// recognizer. Any events buffered while no observer was attached are replayed
/// immediately to the first observer registered.
pub fn observe_speech_events(
    observer: impl Fn(SpeechEvent) + Send + Sync + 'static,
) -> SpeechObserver {
    let id = NEXT_OBSERVER_ID.fetch_add(1, Ordering::Relaxed);
    let cb: EventObserverFn = Arc::new(observer);
    let replay = {
        let mut hub = lock_hub();
        hub.observers.push((id, Arc::clone(&cb)));
        std::mem::take(&mut hub.pending_events)
    };
    for event in replay {
        cb(event);
    }
    SpeechObserver { id }
}

/// Collects speech recognition events scoped to the current composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberSpeechEvents() -> EventStream<SpeechEvent> {
    rememberEventStream((), |sender| {
        observe_speech_events(move |event| sender.send(event))
    })
}

#[cfg(test)]
#[path = "tests/speech_tests.rs"]
mod tests;
