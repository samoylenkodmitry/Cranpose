//! Cross-platform native incoming and active call screen integration.
//!
//! Bridges VoIP apps to the operating system's native telephony UI:
//! - iOS and macOS: CallKit (`CXProvider`, `CXCallController`, lock-screen sheet,
//!   CarPlay, Bluetooth headset answer/end controls).
//! - Android: self-managed `TelecomManager` `ConnectionService` and
//!   `Notification.CallStyle` incoming/ongoing call actions.
//! - Desktop without CallKit, Web, watchOS, and CranOS: clean `Unsupported`
//!   fallback so callers fall back to their in-app call overlay with zero
//!   platform `#[cfg]` branches.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use cranpose_core::{EventStream, rememberEventStream};
use portable_atomic::{AtomicU64, Ordering};
use thiserror::Error;

const MAX_PENDING_EVENTS: usize = 16;

/// Whether a reported call carries voice only or includes video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallUiMedia {
    /// Voice-only call.
    Audio,
    /// Video call.
    Video,
}

/// Caller or callee metadata displayed on the native incoming/active call UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallUiDescriptor {
    /// Application-assigned unique call identifier.
    pub call_id: u64,
    /// Caller or callee name rendered on the lock screen and call sheet.
    pub display_name: String,
    /// Secondary address or handle shown by the OS (phone, `@username`, or URI).
    pub handle: String,
    /// Whether the call is audio-only or video-capable.
    pub media: CallUiMedia,
}

impl CallUiDescriptor {
    /// Creates a descriptor for an audio call.
    #[must_use]
    pub fn audio(call_id: u64, display_name: impl Into<String>, handle: impl Into<String>) -> Self {
        Self {
            call_id,
            display_name: display_name.into(),
            handle: handle.into(),
            media: CallUiMedia::Audio,
        }
    }

    /// Creates a descriptor for a video call.
    #[must_use]
    pub fn video(call_id: u64, display_name: impl Into<String>, handle: impl Into<String>) -> Self {
        Self {
            call_id,
            display_name: display_name.into(),
            handle: handle.into(),
            media: CallUiMedia::Video,
        }
    }

    /// Validates that required fields are non-empty before invoking a backend.
    fn validate(&self) -> Result<(), CallUiError> {
        if self.call_id == 0 {
            return Err(CallUiError::InvalidDescriptor(
                "call_id must be non-zero".to_owned(),
            ));
        }
        if self.display_name.trim().is_empty() {
            return Err(CallUiError::InvalidDescriptor(
                "display_name must not be empty".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Reason a call ended, reported to the OS so call sheets and system logs
/// dismiss with the appropriate outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallUiEndReason {
    /// Remote party hung up.
    RemoteEnded,
    /// Local user hung up or declined from inside the app.
    LocalEnded,
    /// Call failed due to network or signaling failure.
    Failed,
    /// Incoming call rang out without being answered.
    Unanswered,
    /// Call was answered on another logged-in device.
    AnsweredElsewhere,
    /// Call was declined on another logged-in device.
    DeclinedElsewhere,
}

/// User action originating from the OS native call screen or headset controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallUiEvent {
    /// User answered the incoming call on the system sheet.
    Answer(u64),
    /// User declined the incoming call before connecting.
    Decline(u64),
    /// User ended the active or outgoing call.
    End(u64),
    /// User toggled microphone mute from the system call UI.
    SetMuted {
        /// Identifier of the affected call.
        call_id: u64,
        /// `true` when the microphone should be muted.
        muted: bool,
    },
    /// User toggled call hold from the system call UI.
    SetHeld {
        /// Identifier of the affected call.
        call_id: u64,
        /// `true` when the call should be placed on hold.
        held: bool,
    },
}

/// Error returned when reporting call state to the OS native call screen.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum CallUiError {
    /// No native call UI backend is installed on this platform.
    #[error("native call UI is not available on this platform")]
    Unsupported,
    /// Call descriptor failed validation.
    #[error("invalid call descriptor: {0}")]
    InvalidDescriptor(String),
    /// Platform telephony service rejected the call update.
    #[error("native call UI failed: {0}")]
    Failed(String),
}

/// Whether the call's microphone is muted in the OS call UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallMuteState {
    /// Microphone is active.
    Unmuted,
    /// Microphone is muted.
    Muted,
}

impl CallMuteState {
    /// Converts a boolean mute flag into a [`CallMuteState`].
    #[must_use]
    pub const fn from_muted(muted: bool) -> Self {
        if muted { Self::Muted } else { Self::Unmuted }
    }

    /// Returns `true` when muted.
    #[must_use]
    pub const fn is_muted(self) -> bool {
        matches!(self, Self::Muted)
    }
}

/// Platform backend registered by Apple CallKit or Android Telecom.
pub trait CallUiBackend: Send + Sync {
    /// Presents a native incoming call sheet for `call`.
    fn report_incoming_call(&self, call: &CallUiDescriptor) -> Result<(), CallUiError>;

    /// Registers a native outgoing call session for `call`.
    fn report_outgoing_call(&self, call: &CallUiDescriptor) -> Result<(), CallUiError>;

    /// Marks `call_id` as connected (active audio/video in progress).
    fn report_call_connected(&self, call_id: u64) -> Result<(), CallUiError>;

    /// Dismisses the native call UI for `call_id` with `reason`.
    fn report_call_ended(&self, call_id: u64, reason: CallUiEndReason) -> Result<(), CallUiError>;

    /// Synchronizes the system mute indicator with in-app mute state.
    fn set_call_muted(&self, call_id: u64, state: CallMuteState) -> Result<(), CallUiError>;
}

/// Shared handle to the active platform call UI backend.
pub type CallUiBackendRef = Arc<dyn CallUiBackend>;

type EventObserverFn = Arc<dyn Fn(CallUiEvent) + Send + Sync>;

#[derive(Default)]
struct CallUiHub {
    backend: Option<CallUiBackendRef>,
    observers: Vec<(u64, EventObserverFn)>,
    pending_events: Vec<CallUiEvent>,
}

static CALL_UI_HUB: OnceLock<Mutex<CallUiHub>> = OnceLock::new();
static NEXT_OBSERVER_ID: AtomicU64 = AtomicU64::new(1);

fn lock_hub() -> std::sync::MutexGuard<'static, CallUiHub> {
    CALL_UI_HUB
        .get_or_init(|| Mutex::new(CallUiHub::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Guard keeping a [`CallUiEvent`] observer registered until dropped.
pub struct CallUiObserver {
    id: u64,
}

impl Drop for CallUiObserver {
    fn drop(&mut self) {
        lock_hub().observers.retain(|(id, _)| *id != self.id);
    }
}

/// Installs or clears the platform native call UI backend.
pub fn set_platform_call_ui(backend: Option<CallUiBackendRef>) {
    let mut hub = lock_hub();
    hub.backend = backend;
    if hub.backend.is_none() {
        hub.pending_events.clear();
    }
}

/// Returns `true` when a native call UI backend is installed on this platform.
#[must_use]
pub fn call_ui_supported() -> bool {
    lock_hub().backend.is_some()
}

fn active_backend() -> Result<CallUiBackendRef, CallUiError> {
    lock_hub().backend.clone().ok_or(CallUiError::Unsupported)
}

/// Presents a native incoming call screen for `call`.
pub fn report_incoming_call(call: &CallUiDescriptor) -> Result<(), CallUiError> {
    call.validate()?;
    active_backend()?.report_incoming_call(call)
}

/// Reports a new outgoing call to the OS call manager.
pub fn report_outgoing_call(call: &CallUiDescriptor) -> Result<(), CallUiError> {
    call.validate()?;
    active_backend()?.report_outgoing_call(call)
}

/// Marks an incoming or outgoing call as connected in the native call UI.
pub fn report_call_connected(call_id: u64) -> Result<(), CallUiError> {
    if call_id == 0 {
        return Err(CallUiError::InvalidDescriptor(
            "call_id must be non-zero".to_owned(),
        ));
    }
    active_backend()?.report_call_connected(call_id)
}

/// Ends and dismisses the native call UI for `call_id`.
pub fn report_call_ended(call_id: u64, reason: CallUiEndReason) -> Result<(), CallUiError> {
    if call_id == 0 {
        return Err(CallUiError::InvalidDescriptor(
            "call_id must be non-zero".to_owned(),
        ));
    }
    active_backend()?.report_call_ended(call_id, reason)
}

/// Updates the OS mute indicator for `call_id` to match in-app microphone state.
pub fn set_call_ui_muted(call_id: u64, state: CallMuteState) -> Result<(), CallUiError> {
    if call_id == 0 {
        return Err(CallUiError::InvalidDescriptor(
            "call_id must be non-zero".to_owned(),
        ));
    }
    active_backend()?.set_call_muted(call_id, state)
}

/// Publishes a user action received from CallKit, Android Telecom, or a test
/// backend to all registered observers (buffering briefly if none is attached
/// yet while the app wakes from a lock-screen tap).
pub fn publish_call_ui_event(event: CallUiEvent) {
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
        observer(event);
    }
}

/// Drains any buffered [`CallUiEvent`]s published while no observer was active.
#[must_use]
pub fn drain_call_ui_events() -> Vec<CallUiEvent> {
    std::mem::take(&mut lock_hub().pending_events)
}

/// Registers an observer for [`CallUiEvent`] actions from the OS call UI.
///
/// Any events buffered while the app was waking up are delivered immediately
/// to the first observer registered.
pub fn observe_call_ui_events(
    observer: impl Fn(CallUiEvent) + Send + Sync + 'static,
) -> CallUiObserver {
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
    CallUiObserver { id }
}

/// Collects native incoming/active call UI events scoped to the composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberCallUiEvents() -> EventStream<CallUiEvent> {
    rememberEventStream((), |sender| {
        observe_call_ui_events(move |event| sender.send(event))
    })
}

#[cfg(test)]
#[path = "tests/call_ui_tests.rs"]
mod tests;
