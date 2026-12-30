use std::sync::{Arc, Mutex, PoisonError};

use super::*;
use crate::{registry::test_service_guard, run_test_composition};

struct RecordingBadge {
    counts: Mutex<Vec<u32>>,
}

impl RecordingBadge {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            counts: Mutex::new(Vec::new()),
        })
    }

    fn counts(&self) -> Vec<u32> {
        self.counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl AppBadgeBackend for RecordingBadge {
    fn set_count(&self, count: u32) {
        self.counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(count);
    }
}

#[test]
fn badge_count_deduplicates_and_replays_on_late_registration() {
    let _guard = test_service_guard();
    assert!(!app_badge_supported());

    set_app_badge_count(7);
    assert_eq!(app_badge_count(), 7);

    let backend = RecordingBadge::new();
    set_platform_app_badge(Arc::clone(&backend) as AppBadgeBackendRef);
    assert!(app_badge_supported());
    assert_eq!(backend.counts(), vec![7]);

    // Duplicate value does not re-send to the backend.
    set_app_badge_count(7);
    assert_eq!(backend.counts(), vec![7]);

    set_app_badge_count(12);
    clear_app_badge();
    assert_eq!(app_badge_count(), 0);
    assert_eq!(backend.counts(), vec![7, 12, 0]);
}

#[test]
fn app_badge_count_composable_updates_backend() {
    let _guard = test_service_guard();
    let backend = RecordingBadge::new();
    set_platform_app_badge(Arc::clone(&backend) as AppBadgeBackendRef);

    let mut composition = run_test_composition(|| AppBadgeCount(4));
    assert_eq!(app_badge_count(), 4);
    assert_eq!(backend.counts(), vec![4]);

    composition
        .render(location_key(file!(), line!(), column!()), || {
            AppBadgeCount(0);
        })
        .expect("recompose clearing badge succeeds");
    assert_eq!(app_badge_count(), 0);
    assert_eq!(backend.counts(), vec![4, 0]);
}
