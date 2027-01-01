use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use super::*;

static SERIAL: Mutex<()> = Mutex::new(());

struct FakeProvider {
    available: bool,
    permission: Mutex<LocationPermission>,
    asked: AtomicUsize,
    starts: Mutex<Vec<LocationAccuracy>>,
    stops: AtomicUsize,
}

impl FakeProvider {
    fn new(permission: LocationPermission) -> Arc<Self> {
        Arc::new(Self {
            available: true,
            permission: Mutex::new(permission),
            asked: AtomicUsize::new(0),
            starts: Mutex::new(Vec::new()),
            stops: AtomicUsize::new(0),
        })
    }
}

impl LocationProvider for FakeProvider {
    fn available(&self) -> bool {
        self.available
    }

    fn permission(&self) -> LocationPermission {
        *self.permission.lock().expect("permission lock")
    }

    fn request_permission(&self) {
        self.asked.fetch_add(1, Ordering::AcqRel);
    }

    fn start(&self, accuracy: LocationAccuracy) -> Result<(), LocationError> {
        self.starts.lock().expect("starts lock").push(accuracy);
        Ok(())
    }

    fn stop(&self) {
        self.stops.fetch_add(1, Ordering::AcqRel);
    }
}

#[test]
fn location_lifecycle_ref_counts_accuracy_upgrades_and_filters_invalid_fixes() {
    let _guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    clear_platform_location();

    assert!(!location_available());
    assert_eq!(location_permission(), LocationPermission::Denied);
    request_location_permission();
    let _idle = observe_location(Some(LocationAccuracy::Coarse), |_| {});
    assert_eq!(location().status, LocationStatus::Unavailable);
    drop(_idle);

    let provider = FakeProvider::new(LocationPermission::NotAsked);
    set_platform_location(Arc::clone(&provider) as LocationProviderRef);
    assert!(location_available());
    assert_eq!(location_permission(), LocationPermission::NotAsked);

    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);
    let coarse = observe_location(Some(LocationAccuracy::Coarse), move |reading| {
        seen_cb.lock().expect("seen lock").push(reading);
    });
    assert_eq!(location().status, LocationStatus::NeedsPermission);
    assert!(provider.starts.lock().expect("starts").is_empty());

    request_location_permission();
    assert_eq!(provider.asked.load(Ordering::Acquire), 1);
    *provider.permission.lock().expect("perm") = LocationPermission::Granted;
    publish_location_permission(true);
    assert_eq!(location().status, LocationStatus::Acquiring);
    assert_eq!(
        provider.starts.lock().expect("starts").as_slice(),
        &[LocationAccuracy::Coarse]
    );

    // Invalid coordinates are rejected and never exposed via live_fix().
    publish_location(LocationReading {
        status: LocationStatus::Live,
        fix: Some(LocationFix {
            latitude: 95.0,
            longitude: 10.0,
            horizontal_accuracy_m: Some(5.0),
            altitude_m: None,
            heading_deg: None,
            speed_mps: None,
            timestamp_ms: 1_700_000_000_000,
        }),
    });
    assert_eq!(location().status, LocationStatus::Acquiring);
    assert_eq!(location().live_fix(), None);

    // Valid fix publishes cleanly.
    let valid_fix = LocationFix {
        latitude: 45.2671,
        longitude: 19.8335,
        horizontal_accuracy_m: Some(8.5),
        altitude_m: Some(82.0),
        heading_deg: Some(120.0),
        speed_mps: Some(1.4),
        timestamp_ms: 1_700_000_001_000,
    };
    publish_location(LocationReading {
        status: LocationStatus::Live,
        fix: Some(valid_fix),
    });
    assert_eq!(location().live_fix(), Some(valid_fix));

    // A second Fine reader upgrades accuracy without losing the live fix, and
    // dropping it downgrades back to Coarse while the first reader stays active.
    let fine = observe_location(Some(LocationAccuracy::Fine), |_| {});
    assert_eq!(
        provider.starts.lock().expect("starts").as_slice(),
        &[LocationAccuracy::Coarse, LocationAccuracy::Fine]
    );
    assert_eq!(location().live_fix(), Some(valid_fix));
    drop(fine);
    assert_eq!(
        provider.starts.lock().expect("starts").as_slice(),
        &[
            LocationAccuracy::Coarse,
            LocationAccuracy::Fine,
            LocationAccuracy::Coarse
        ]
    );
    assert_eq!(provider.stops.load(Ordering::Acquire), 0);

    // Dropping the last reader stops hardware and transitions to Idle.
    drop(coarse);
    assert_eq!(provider.stops.load(Ordering::Acquire), 1);
    assert_eq!(location().status, LocationStatus::Idle);
    assert_eq!(location().live_fix(), None);

    // Denied permission updates status and does not start tracking.
    *provider.permission.lock().expect("perm") = LocationPermission::Denied;
    publish_location_permission(false);
    assert_eq!(location().status, LocationStatus::Denied);
    assert!(
        seen.lock()
            .expect("seen")
            .iter()
            .any(|r| r.live_fix() == Some(valid_fix))
    );

    clear_platform_location();
}
