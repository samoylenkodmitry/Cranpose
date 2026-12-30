//! Media output routing across platforms (iOS AirPlay / `AVAudioSession`,
//! Android `MediaRouter` & system output switcher, Web Remote Playback API,
//! and desktop external displays / Sound settings).
//!
//! Applications query [`media_route_state`] or [`rememberMediaRouteState`] to
//! inspect available and active audio/video output routes (local speaker,
//! headphones, Bluetooth, AirPlay, Cast, or external displays), call
//! [`show_media_route_picker`] to open the native route switcher sheet, or call
//! [`select_media_route`] to switch directly when supported by the platform.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use cranpose_core::{State, rememberEventStream};
use portable_atomic::{AtomicU64, Ordering};
use thiserror::Error;

use crate::registry::ServiceRegistry;

/// High-level category of a media output destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaRouteKind {
    /// Built-in device speaker or receiver.
    LocalSpeaker,
    /// Wired headphones or headset.
    Headphones,
    /// Wireless Bluetooth audio output.
    Bluetooth,
    /// Apple AirPlay audio or video destination.
    AirPlay,
    /// Cast / DLNA / browser Remote Playback receiver.
    Cast,
    /// Wired external display (HDMI, DisplayPort, Thunderbolt, desktop monitor).
    ExternalDisplay,
    /// Another platform-defined route type.
    Other,
}

impl MediaRouteKind {
    /// Whether this route delivers output to a remote or external target rather
    /// than the device's built-in speaker.
    #[must_use]
    pub const fn is_remote(self) -> bool {
        matches!(self, Self::AirPlay | Self::Cast | Self::ExternalDisplay)
    }
}

/// One audio or video output route reported by the operating system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaRoute {
    /// Platform-stable route identifier passed to [`select_media_route`].
    pub id: String,
    /// User-visible device or screen name.
    pub name: String,
    /// Route category.
    pub kind: MediaRouteKind,
    /// Whether playback is currently routed to this destination.
    pub active: bool,
    /// Whether this route accepts video / screen playback in addition to audio.
    pub supports_video: bool,
}

/// Observable snapshot of available media routes and route-picker support.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaRouteState {
    /// Currently active media output route, if known.
    pub active: Option<MediaRoute>,
    /// All routes currently visible to the platform.
    pub routes: Vec<MediaRoute>,
    /// Whether [`show_media_route_picker`] can present a system route picker.
    pub picker_supported: bool,
}

/// Failure modes returned by [`show_media_route_picker`] and [`select_media_route`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum MediaRouteError {
    /// The active platform does not expose a route picker or route selection API.
    #[error("media output routing is not supported on this platform")]
    Unsupported,
    /// No route with the requested identifier is currently available.
    #[error("unknown media route: {0}")]
    NotFound(String),
    /// The operating system rejected or failed to open/switch the route.
    #[error("failed to change media output route: {0}")]
    Failed(String),
}

/// Platform backend implementing media output route discovery and switching.
pub trait MediaRouteBackend: Send + Sync {
    /// Whether the platform can present a native media output picker.
    fn supports_route_picker(&self) -> bool {
        false
    }

    /// Reads the current output routes and active route.
    fn current_state(&self) -> MediaRouteState;

    /// Opens the operating system's native media output / AirPlay / Cast picker.
    fn show_route_picker(&self) -> Result<(), MediaRouteError> {
        Err(MediaRouteError::Unsupported)
    }

    /// Switches media playback directly to the route identified by `route_id`.
    fn select_route(&self, _route_id: &str) -> Result<(), MediaRouteError> {
        Err(MediaRouteError::Unsupported)
    }
}

/// Shared handle to a [`MediaRouteBackend`].
pub type MediaRouteBackendRef = Arc<dyn MediaRouteBackend>;

type RouteObserverFn = Arc<dyn Fn(MediaRouteState) + Send + Sync>;

#[derive(Default)]
struct MediaRouteHub {
    observers: Vec<(u64, RouteObserverFn)>,
    override_state: Option<MediaRouteState>,
}

static BACKEND: ServiceRegistry<dyn MediaRouteBackend> = ServiceRegistry::new();
static HUB: OnceLock<Mutex<MediaRouteHub>> = OnceLock::new();
static NEXT_OBSERVER_ID: AtomicU64 = AtomicU64::new(1);

fn lock_hub() -> std::sync::MutexGuard<'static, MediaRouteHub> {
    HUB.get_or_init(|| Mutex::new(MediaRouteHub::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn backend() -> Option<MediaRouteBackendRef> {
    #[cfg(all(target_arch = "wasm32", feature = "web-services"))]
    BACKEND.adopt(crate::web::media_route::backend);
    BACKEND.get()
}

fn snapshot_observers() -> Vec<RouteObserverFn> {
    let Some(hub) = HUB.get() else {
        return Vec::new();
    };
    hub.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .observers
        .iter()
        .map(|(_, observer)| Arc::clone(observer))
        .collect()
}

fn notify_observers() {
    let observers = snapshot_observers();
    if observers.is_empty() {
        return;
    }
    let state = media_route_state();
    for observer in observers {
        observer(state.clone());
    }
}

/// Keeps an [`observe_media_routes`] subscription alive until dropped.
pub struct MediaRouteObserver {
    id: u64,
}

impl Drop for MediaRouteObserver {
    fn drop(&mut self) {
        if let Some(hub) = HUB.get() {
            hub.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .observers
                .retain(|(id, _)| *id != self.id);
        }
    }
}

/// Installs the platform media-route backend, replacing any previous one.
pub fn set_platform_media_route(backend: MediaRouteBackendRef) {
    lock_hub().override_state = None;
    BACKEND.set(backend);
    notify_observers();
}

/// Removes any registered media-route backend (tests and teardown).
pub fn clear_platform_media_route() {
    BACKEND.clear();
    if let Some(hub) = HUB.get() {
        let mut guard = hub.lock().unwrap_or_else(PoisonError::into_inner);
        guard.observers.clear();
        guard.override_state = None;
    }
}

/// Current [`MediaRouteState`] snapshot.
#[must_use]
pub fn media_route_state() -> MediaRouteState {
    if let Some(hub) = HUB.get()
        && let Some(state) = &hub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .override_state
    {
        return state.clone();
    }
    backend().map_or_else(MediaRouteState::default, |b| b.current_state())
}

/// Whether the active platform can open a native output route picker.
#[must_use]
pub fn media_route_picker_supported() -> bool {
    backend().is_some_and(|b| b.supports_route_picker()) || media_route_state().picker_supported
}

/// Presents the operating system's native media output / remote-screen picker.
pub fn show_media_route_picker() -> Result<(), MediaRouteError> {
    let Some(b) = backend() else {
        return Err(MediaRouteError::Unsupported);
    };
    b.show_route_picker()
}

/// Selects a specific media output route by its [`MediaRoute::id`].
pub fn select_media_route(route_id: &str) -> Result<(), MediaRouteError> {
    let trimmed = route_id.trim();
    if trimmed.is_empty() {
        return Err(MediaRouteError::NotFound(String::new()));
    }
    let Some(b) = backend() else {
        return Err(MediaRouteError::Unsupported);
    };
    b.select_route(trimmed)?;
    let updated = b.current_state();
    publish_media_route_state(updated);
    Ok(())
}

/// Publishes an updated [`MediaRouteState`] reported asynchronously by the OS.
pub fn publish_media_route_state(state: MediaRouteState) {
    lock_hub().override_state = Some(state);
    notify_observers();
}

/// Registers `observer` for [`MediaRouteState`] updates. Composables should
/// use [`rememberMediaRouteState`] instead.
pub fn observe_media_routes(
    observer: impl Fn(MediaRouteState) + Send + Sync + 'static,
) -> MediaRouteObserver {
    let id = NEXT_OBSERVER_ID.fetch_add(1, Ordering::Relaxed);
    lock_hub().observers.push((id, Arc::new(observer)));
    MediaRouteObserver { id }
}

/// Observes [`MediaRouteState`] reactively inside composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberMediaRouteState() -> State<MediaRouteState> {
    let updates = rememberEventStream((), |sender| {
        observe_media_routes(move |state| sender.send(state))
    });
    cranpose_core::collectAsState(updates, (), media_route_state())
}

#[cfg(test)]
#[path = "tests/media_route_tests.rs"]
mod tests;
