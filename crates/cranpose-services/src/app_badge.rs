//! Application icon badge count (macOS Dock tile, iOS SpringBoard badge, Web
//! Badging API).
//!
//! Applications report their unread or pending item count through
//! [`set_app_badge_count`] or declaratively with [`AppBadgeCount`]. A count of
//! `0` clears the badge. Platforms without an icon badge keep the reported
//! count in memory and ignore the native display step.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

use cranpose_core::{DisposableEffectResult, caller_location_key, location_key};

use crate::registry::ServiceRegistry;

/// Platform backend that displays an integer badge on the application icon.
pub trait AppBadgeBackend: Send + Sync {
    /// Displays `count` on the application icon, or clears the badge when
    /// `count == 0`.
    fn set_count(&self, count: u32);

    /// Whether the platform shows an application icon badge.
    fn supports_badge(&self) -> bool {
        true
    }
}

/// Shared handle to an [`AppBadgeBackend`].
pub type AppBadgeBackendRef = Arc<dyn AppBadgeBackend>;

static BACKEND: ServiceRegistry<dyn AppBadgeBackend> = ServiceRegistry::new();
static CURRENT_COUNT: AtomicU32 = AtomicU32::new(0);
static HAS_REPORTED: AtomicBool = AtomicBool::new(false);

/// Installs the platform application-badge backend, replacing any previous one.
///
/// If a count was already set before registration, the backend receives it
/// immediately.
pub fn set_platform_app_badge(backend: AppBadgeBackendRef) {
    let reported = HAS_REPORTED.load(Ordering::Acquire);
    let count = CURRENT_COUNT.load(Ordering::Acquire);
    BACKEND.set(Arc::clone(&backend));
    if reported {
        backend.set_count(count);
    }
}

/// Removes any registered application-badge backend (tests and teardown).
pub fn clear_platform_app_badge() {
    BACKEND.clear();
    CURRENT_COUNT.store(0, Ordering::Release);
    HAS_REPORTED.store(false, Ordering::Release);
}

/// Updates the application icon badge count. Passing `0` clears the badge.
///
/// Repeated calls with the same value are deduplicated so recompositions do
/// not send redundant platform IPC.
pub fn set_app_badge_count(count: u32) {
    let previous = CURRENT_COUNT.swap(count, Ordering::AcqRel);
    let first = !HAS_REPORTED.swap(true, Ordering::AcqRel);
    if !first && previous == count {
        return;
    }
    if let Some(backend) = BACKEND.get() {
        backend.set_count(count);
    }
}

/// Clears the application icon badge (`set_app_badge_count(0)`).
pub fn clear_app_badge() {
    set_app_badge_count(0);
}

/// The most recently reported application icon badge count.
pub fn app_badge_count() -> u32 {
    CURRENT_COUNT.load(Ordering::Acquire)
}

/// Whether the installed platform backend displays an application icon badge.
pub fn app_badge_supported() -> bool {
    BACKEND
        .get()
        .is_some_and(|backend| backend.supports_badge())
}

/// Keeps the platform application icon badge synchronized with `count` while
/// this call stays in composition.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn AppBadgeCount(count: u32) {
    cranpose_core::__disposable_effect_impl(
        caller_location_key().scoped(location_key!()),
        count,
        move |_scope| {
            set_app_badge_count(count);
            DisposableEffectResult::default()
        },
    );
}

#[cfg(test)]
#[path = "tests/app_badge_tests.rs"]
mod tests;
