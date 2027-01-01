//! Screen-capture protection and screenshot detection.
//!
//! Sensitive screens (such as secret chats, passcodes, or authentication views)
//! hold a [`ScreenProtectionLease`] via [`acquire_screen_protection`] or mount
//! [`ProtectScreenCapture`] while visible. Protection is reference-counted: the
//! platform enables capture protection while at least one lease is alive and
//! disables it when the last lease drops.
//!
//! Platforms that report screenshot captures (such as iOS
//! `UIApplicationUserDidTakeScreenshotNotification` and Android 14+
//! `Activity.ScreenCaptureCallback`) publish [`ScreenshotEvent`] values through
//! [`publish_screenshot_event`]. Composables collect them via
//! [`rememberScreenshotEvents`].

use std::sync::{
    Arc, Mutex, OnceLock, PoisonError,
    atomic::{AtomicUsize, Ordering},
};

use cranpose_core::{
    DisposableEffectResult, EventStream, ProcessIds, caller_location_key, location_key,
    rememberEventStream,
};

use crate::{clock::unix_time_ms, registry::ServiceRegistry};

/// A screenshot reported by the host platform while the application is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenshotEvent {
    /// Unix epoch timestamp in milliseconds when the screenshot was reported,
    /// if the platform clock is available.
    pub timestamp_ms: Option<u64>,
}

impl ScreenshotEvent {
    /// Captures a screenshot event stamped with the current platform clock.
    pub fn now() -> Self {
        let millis = unix_time_ms();
        Self {
            timestamp_ms: (millis > 0).then_some(millis),
        }
    }
}

/// Platform backend for window capture protection and screenshot detection.
pub trait ScreenPrivacyBackend: Send + Sync {
    /// Enables or disables platform screen-capture / screen-recording
    /// protection on the application's windows (for example Android
    /// `FLAG_SECURE`, macOS `NSWindow.sharingType`, Windows
    /// `SetWindowDisplayAffinity`).
    fn set_capture_protected(&self, protected: bool);

    /// Whether the platform enforces window capture protection.
    fn supports_capture_protection(&self) -> bool {
        true
    }

    /// Whether the platform delivers [`ScreenshotEvent`] notifications when
    /// the user takes a screenshot.
    fn supports_screenshot_detection(&self) -> bool {
        false
    }
}

/// Shared handle to a [`ScreenPrivacyBackend`].
pub type ScreenPrivacyBackendRef = Arc<dyn ScreenPrivacyBackend>;

static BACKEND: ServiceRegistry<dyn ScreenPrivacyBackend> = ServiceRegistry::new();
static ACTIVE_PROTECTION_LEASES: AtomicUsize = AtomicUsize::new(0);

/// Installs the platform screen-privacy backend, replacing any previous one.
///
/// If at least one [`ScreenProtectionLease`] is already active, the backend is
/// immediately informed so protection applies without waiting for another
/// transition.
pub fn set_platform_screen_privacy(backend: ScreenPrivacyBackendRef) {
    if is_screen_capture_protected() {
        backend.set_capture_protected(true);
    }
    BACKEND.set(backend);
}

/// Removes any registered screen-privacy backend (tests and teardown).
pub fn clear_platform_screen_privacy() {
    BACKEND.clear();
}

/// Whether the installed platform backend enforces screen-capture protection.
pub fn screen_capture_protection_supported() -> bool {
    BACKEND
        .get()
        .is_some_and(|backend| backend.supports_capture_protection())
}

/// Whether the installed platform backend reports user screenshots via
/// [`rememberScreenshotEvents`].
pub fn screenshot_detection_supported() -> bool {
    BACKEND
        .get()
        .is_some_and(|backend| backend.supports_screenshot_detection())
}

/// Whether at least one [`ScreenProtectionLease`] is currently active.
pub fn is_screen_capture_protected() -> bool {
    ACTIVE_PROTECTION_LEASES.load(Ordering::Acquire) != 0
}

/// RAII lease keeping platform screen-capture protection enabled until dropped.
#[derive(Debug)]
pub struct ScreenProtectionLease {
    _private: (),
}

impl Drop for ScreenProtectionLease {
    fn drop(&mut self) {
        if ACTIVE_PROTECTION_LEASES.fetch_sub(1, Ordering::AcqRel) == 1
            && let Some(backend) = BACKEND.get()
        {
            backend.set_capture_protected(false);
        }
    }
}

/// Acquires screen-capture protection until the returned lease is dropped.
///
/// Multiple active leases are reference-counted: the platform backend is
/// notified on the `0 -> 1` and `1 -> 0` transitions only.
pub fn acquire_screen_protection() -> ScreenProtectionLease {
    if ACTIVE_PROTECTION_LEASES.fetch_add(1, Ordering::AcqRel) == 0
        && let Some(backend) = BACKEND.get()
    {
        backend.set_capture_protected(true);
    }
    ScreenProtectionLease { _private: () }
}

/// Keeps platform screen-capture protection active while this call stays in
/// composition and `enabled` is `true`.
///
/// Multiple active callers are reference-counted via [`ScreenProtectionLease`].
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn ProtectScreenCapture(enabled: bool) {
    cranpose_core::__disposable_effect_impl(
        caller_location_key().scoped(location_key!()),
        enabled,
        move |scope| {
            if !enabled {
                return DisposableEffectResult::default();
            }
            let lease = acquire_screen_protection();
            scope.on_dispose(move || drop(lease))
        },
    );
}

type Observer = Arc<dyn Fn(ScreenshotEvent) + Send + Sync>;

struct Registry {
    observers: Vec<(u64, Observer)>,
}

impl Registry {
    fn new() -> Self {
        Self {
            observers: Vec::new(),
        }
    }

    fn observe(&mut self, id: u64, observer: Observer) {
        self.observers.push((id, observer));
    }

    fn snapshot(&self) -> Vec<Observer> {
        self.observers
            .iter()
            .map(|(_, observer)| Arc::clone(observer))
            .collect()
    }

    fn remove(&mut self, id: u64) {
        self.observers.retain(|(existing, _)| *existing != id);
    }
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::new()))
}

static NEXT_OBSERVER_ID: ProcessIds = ProcessIds::starting_at(1);

/// Keeps a screenshot observer registered until dropped.
pub struct ScreenshotObserver {
    id: u64,
}

impl Drop for ScreenshotObserver {
    fn drop(&mut self) {
        registry()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(self.id);
    }
}

/// Registers `observer` to receive platform screenshot notifications until the
/// returned handle is dropped.
///
/// Composables should collect [`rememberScreenshotEvents`] instead of calling
/// this directly.
pub fn observe_screenshots(
    observer: impl Fn(ScreenshotEvent) + Send + Sync + 'static,
) -> ScreenshotObserver {
    let id = NEXT_OBSERVER_ID.next();
    let observer: Observer = Arc::new(observer);
    registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .observe(id, observer);
    ScreenshotObserver { id }
}

/// Publishes a platform screenshot notification to all active observers.
///
/// Callable from any thread; [`rememberScreenshotEvents`] delivers events onto
/// the UI runtime.
pub fn publish_screenshot_event(event: ScreenshotEvent) {
    let observers = {
        let guard = registry().lock().unwrap_or_else(PoisonError::into_inner);
        guard.snapshot()
    };
    for observer in observers {
        observer(event);
    }
}

/// Collects platform screenshot notifications for as long as this call stays
/// in composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberScreenshotEvents() -> EventStream<ScreenshotEvent> {
    rememberEventStream((), |sender| {
        observe_screenshots(move |event| sender.send(event))
    })
}

#[cfg(test)]
#[path = "tests/screen_privacy_tests.rs"]
mod tests;
