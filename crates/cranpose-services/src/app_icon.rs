//! Application icon switching across platforms (iOS `setAlternateIconName`,
//! macOS Dock icon, Android launcher `<activity-alias>`, Web favicon).
//!
//! Applications query [`app_icon_state`] or [`rememberAppIconState`] to inspect
//! whether alternate icons are supported, which alternate icon names the bundle
//! declares, and which icon is active (`None` for the primary default icon).
//! Calling [`set_app_icon`] requests a change and reports whether the OS
//! applied it immediately ([`AppIconOutcome::Applied`]) or is presenting a
//! system confirmation prompt ([`AppIconOutcome::PendingConfirmation`]).

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use cranpose_core::{State, rememberEventStream};
use portable_atomic::{AtomicU64, Ordering};
use thiserror::Error;

use crate::registry::ServiceRegistry;

/// How the operating system handled an application icon change request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppIconOutcome {
    /// The platform switched the icon immediately.
    Applied,
    /// The platform accepted the request and is presenting or awaiting OS
    /// confirmation; [`rememberAppIconState`] updates once it finishes.
    PendingConfirmation,
}

/// Failure modes returned by [`set_app_icon`] and [`reset_app_icon`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum AppIconError {
    /// The active platform or app bundle does not support alternate icons.
    #[error("alternate application icons are not supported on this platform")]
    Unsupported,
    /// The requested icon name is not declared by the application bundle.
    #[error("unknown alternate application icon: {0}")]
    UnknownIcon(String),
    /// The operating system rejected or failed to apply the icon switch.
    #[error("failed to change application icon: {0}")]
    Failed(String),
}

/// Observable snapshot of alternate application icon availability and state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppIconState {
    /// Active alternate icon name, or `None` when using the primary icon.
    pub active: Option<String>,
    /// Alternate icon names declared by the app bundle or page.
    pub available: Vec<String>,
    /// Whether this platform can switch application icons at runtime.
    pub supported: bool,
}

/// Platform backend implementing runtime application icon switching.
pub trait AppIconBackend: Send + Sync {
    /// Whether the platform and bundle support switching application icons.
    fn supports_app_icon(&self) -> bool {
        true
    }

    /// Active alternate icon name, or `None` for the primary icon.
    fn active_icon(&self) -> Option<String> {
        None
    }

    /// Alternate icon names declared by the bundle or host page.
    fn available_icons(&self) -> Vec<String> {
        Vec::new()
    }

    /// Switches to `icon`, or restores the primary default icon when `None`.
    fn set_icon(&self, icon: Option<&str>) -> Result<AppIconOutcome, AppIconError>;
}

/// Shared handle to an [`AppIconBackend`].
pub type AppIconBackendRef = Arc<dyn AppIconBackend>;

type IconObserverFn = Arc<dyn Fn(AppIconState) + Send + Sync>;

#[derive(Default)]
struct AppIconHub {
    observers: Vec<(u64, IconObserverFn)>,
    override_active: Option<Option<String>>,
}

static BACKEND: ServiceRegistry<dyn AppIconBackend> = ServiceRegistry::new();
static HUB: OnceLock<Mutex<AppIconHub>> = OnceLock::new();
static NEXT_OBSERVER_ID: AtomicU64 = AtomicU64::new(1);

fn lock_hub() -> std::sync::MutexGuard<'static, AppIconHub> {
    HUB.get_or_init(|| Mutex::new(AppIconHub::default()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn backend() -> Option<AppIconBackendRef> {
    #[cfg(all(target_arch = "wasm32", feature = "web-services"))]
    BACKEND.adopt(crate::web::app_icon::backend);
    BACKEND.get()
}

fn snapshot_observers() -> Vec<IconObserverFn> {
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
    let state = app_icon_state();
    for observer in observers {
        observer(state.clone());
    }
}

/// Keeps an [`observe_app_icon`] subscription alive until dropped.
pub struct AppIconObserver {
    id: u64,
}

impl Drop for AppIconObserver {
    fn drop(&mut self) {
        if let Some(hub) = HUB.get() {
            hub.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .observers
                .retain(|(id, _)| *id != self.id);
        }
    }
}

/// Installs the platform application-icon backend, replacing any previous one.
pub fn set_platform_app_icon(backend: AppIconBackendRef) {
    lock_hub().override_active = None;
    BACKEND.set(backend);
    notify_observers();
}

/// Removes any registered application-icon backend (tests and teardown).
pub fn clear_platform_app_icon() {
    BACKEND.clear();
    if let Some(hub) = HUB.get() {
        let mut guard = hub.lock().unwrap_or_else(PoisonError::into_inner);
        guard.observers.clear();
        guard.override_active = None;
    }
}

/// Whether the installed platform backend supports switching the app icon.
pub fn app_icon_supported() -> bool {
    backend().is_some_and(|b| b.supports_app_icon())
}

/// Alternate icon names declared by the active bundle or host page.
pub fn available_app_icons() -> Vec<String> {
    backend().map_or_else(Vec::new, |b| b.available_icons())
}

/// Active alternate icon name, or `None` when using the primary default icon.
pub fn active_app_icon() -> Option<String> {
    if let Some(hub) = HUB.get()
        && let Some(active) = &hub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .override_active
    {
        return active.clone();
    }
    backend().and_then(|b| b.active_icon())
}

/// Full current [`AppIconState`] snapshot.
pub fn app_icon_state() -> AppIconState {
    let Some(b) = backend() else {
        return AppIconState::default();
    };
    let active = active_app_icon();
    AppIconState {
        active,
        available: b.available_icons(),
        supported: b.supports_app_icon(),
    }
}

/// Requests switching the application icon to `icon`, or restoring the primary
/// default icon when `icon` is `None`.
pub fn set_app_icon(icon: Option<&str>) -> Result<AppIconOutcome, AppIconError> {
    let normalized = icon.map(str::trim).filter(|name| !name.is_empty());
    let Some(b) = backend() else {
        return Err(AppIconError::Unsupported);
    };
    if !b.supports_app_icon() {
        return Err(AppIconError::Unsupported);
    }
    let outcome = b.set_icon(normalized)?;
    if outcome == AppIconOutcome::Applied {
        publish_app_icon_state(normalized.map(str::to_owned));
    }
    Ok(outcome)
}

/// Restores the primary default application icon (`set_app_icon(None)`).
pub fn reset_app_icon() -> Result<AppIconOutcome, AppIconError> {
    set_app_icon(None)
}

/// Publishes the active application icon name reported by the platform after
/// an immediate or asynchronous icon change completes.
pub fn publish_app_icon_state(active: Option<String>) {
    let normalized = active
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());
    lock_hub().override_active = Some(normalized);
    notify_observers();
}

/// Registers `observer` for [`AppIconState`] updates. Composables should use
/// [`rememberAppIconState`] instead.
pub fn observe_app_icon(
    observer: impl Fn(AppIconState) + Send + Sync + 'static,
) -> AppIconObserver {
    let id = NEXT_OBSERVER_ID.fetch_add(1, Ordering::Relaxed);
    lock_hub().observers.push((id, Arc::new(observer)));
    AppIconObserver { id }
}

/// Observes [`AppIconState`] reactively inside composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberAppIconState() -> State<AppIconState> {
    let updates = rememberEventStream((), |sender| {
        observe_app_icon(move |state| sender.send(state))
    });
    cranpose_core::collectAsState(updates, (), app_icon_state())
}

#[cfg(test)]
#[path = "tests/app_icon_tests.rs"]
mod tests;
