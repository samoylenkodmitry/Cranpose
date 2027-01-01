use std::sync::{Arc, Mutex, PoisonError};

use super::*;
use crate::{registry::test_service_guard, run_test_composition};

struct RecordingPrivacy {
    calls: Mutex<Vec<bool>>,
    supports_protection: bool,
    supports_screenshots: bool,
}

impl RecordingPrivacy {
    fn new(supports_protection: bool, supports_screenshots: bool) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            supports_protection,
            supports_screenshots,
        })
    }

    fn calls(&self) -> Vec<bool> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl ScreenPrivacyBackend for RecordingPrivacy {
    fn set_capture_protected(&self, protected: bool) {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(protected);
    }

    fn supports_capture_protection(&self) -> bool {
        self.supports_protection
    }

    fn supports_screenshot_detection(&self) -> bool {
        self.supports_screenshots
    }
}

#[test]
fn protection_leases_are_reference_counted_and_notify_on_edges() {
    let _guard = test_service_guard();
    let backend = RecordingPrivacy::new(true, true);
    set_platform_screen_privacy(Arc::clone(&backend) as ScreenPrivacyBackendRef);

    assert!(screen_capture_protection_supported());
    assert!(screenshot_detection_supported());
    assert!(!is_screen_capture_protected());

    let first = acquire_screen_protection();
    assert!(is_screen_capture_protected());
    assert_eq!(backend.calls(), vec![true]);

    let second = acquire_screen_protection();
    assert!(is_screen_capture_protected());
    assert_eq!(backend.calls(), vec![true]);

    drop(first);
    assert!(is_screen_capture_protected());
    assert_eq!(backend.calls(), vec![true]);

    drop(second);
    assert!(!is_screen_capture_protected());
    assert_eq!(backend.calls(), vec![true, false]);
}

#[test]
fn late_registered_backend_receives_active_protection() {
    let _guard = test_service_guard();
    let lease = acquire_screen_protection();
    assert!(is_screen_capture_protected());

    let backend = RecordingPrivacy::new(true, false);
    set_platform_screen_privacy(Arc::clone(&backend) as ScreenPrivacyBackendRef);
    assert_eq!(backend.calls(), vec![true]);

    drop(lease);
    assert_eq!(backend.calls(), vec![true, false]);
}

#[test]
fn protect_screen_capture_composable_releases_lease_when_disabled_or_disposed() {
    let _guard = test_service_guard();
    let backend = RecordingPrivacy::new(true, false);
    set_platform_screen_privacy(Arc::clone(&backend) as ScreenPrivacyBackendRef);

    let mut composition = run_test_composition(|| ProtectScreenCapture(true));
    assert!(is_screen_capture_protected());
    assert_eq!(backend.calls(), vec![true]);

    composition
        .render(location_key(file!(), line!(), column!()), || {
            ProtectScreenCapture(false);
        })
        .expect("recompose disabling protection succeeds");
    assert!(!is_screen_capture_protected());
    assert_eq!(backend.calls(), vec![true, false]);
}

#[test]
fn screenshot_events_fan_out_and_stop_after_drop() {
    let _guard = test_service_guard();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);
    let observer = observe_screenshots(move |event| {
        seen_cb
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    });

    let event = ScreenshotEvent {
        timestamp_ms: Some(1_700_000_000_000),
    };
    publish_screenshot_event(event);
    assert_eq!(
        seen.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        &[event]
    );

    drop(observer);
    publish_screenshot_event(ScreenshotEvent {
        timestamp_ms: Some(1_700_000_001_000),
    });
    assert_eq!(seen.lock().unwrap_or_else(PoisonError::into_inner).len(), 1);
}
