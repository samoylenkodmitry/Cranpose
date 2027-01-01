#![expect(unsafe_code, reason = "Objective-C messages to Core Location")]

//! Geographic location on iOS, macOS, and watchOS through Core Location
//! (`CLLocationManager`), active only when the build declares `Use::location`
//! and enables the `location` feature.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use cranpose_services::{
    LocationAccuracy, LocationError, LocationFix, LocationPermission, LocationProvider,
    LocationReading, LocationStatus, publish_location, publish_location_permission,
    set_platform_location,
};
use dispatch2::DispatchQueue;
use objc2::{AnyThread, define_class, msg_send, rc::Retained, runtime::ProtocolObject};
use objc2_core_location::{
    CLAuthorizationStatus, CLLocation, CLLocationManager, CLLocationManagerDelegate,
    kCLLocationAccuracyBest, kCLLocationAccuracyHundredMeters,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};

use crate::capabilities::Backend;

struct Held {
    manager: Retained<CLLocationManager>,
    _delegate: Retained<LocationDelegate>,
}

// SAFETY: `Held` is created and mutated exclusively inside `DispatchQueue::main()`
// closures; Core Location requires `CLLocationManager` interaction on the main run loop.
unsafe impl Send for Held {}

static HELD: Mutex<Option<Held>> = Mutex::new(None);

fn held() -> MutexGuard<'static, Option<Held>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CranposeLocationDelegate"]
    struct LocationDelegate;

    unsafe impl NSObjectProtocol for LocationDelegate {}

    unsafe impl CLLocationManagerDelegate for LocationDelegate {
        #[unsafe(method(locationManagerDidChangeAuthorization:))]
        fn did_change_authorization(&self, manager: &CLLocationManager) {
            let status = authorization_status(manager);
            match status {
                LocationPermission::Granted => publish_location_permission(true),
                LocationPermission::Denied => publish_location_permission(false),
                LocationPermission::NotAsked => {}
            }
        }

        #[unsafe(method(locationManager:didUpdateLocations:))]
        fn did_update_locations(
            &self,
            _manager: &CLLocationManager,
            locations: &NSArray<CLLocation>,
        ) {
            let Some(latest) = locations.lastObject() else {
                return;
            };
            if let Some(fix) = location_to_fix(&latest) {
                publish_location(LocationReading {
                    status: LocationStatus::Live,
                    fix: Some(fix),
                });
            }
        }

        #[unsafe(method(locationManager:didFailWithError:))]
        fn did_fail_with_error(&self, _manager: &CLLocationManager, error: &NSError) {
            log::warn!(
                "cranpose: Core Location failed: {}",
                error.localizedDescription()
            );
        }
    }
);

impl LocationDelegate {
    fn new() -> Retained<Self> {
        // SAFETY: `NSObject` init with no ivars.
        unsafe { msg_send![Self::alloc(), init] }
    }
}

#[doc(hidden)]
pub const LOCATION: Backend = Backend::new(|_| register());

fn register() {
    DispatchQueue::main().exec_async(|| {
        // SAFETY: created and owned on the main thread.
        let manager = unsafe { CLLocationManager::new() };
        let delegate = LocationDelegate::new();
        // SAFETY: delegate is kept alive inside `Held` alongside `manager`.
        unsafe {
            manager.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        }
        *held() = Some(Held {
            manager,
            _delegate: delegate,
        });
        set_platform_location(Arc::new(AppleLocation));
    });
}

fn authorization_status(manager: &CLLocationManager) -> LocationPermission {
    // SAFETY: reading the manager's authorization status.
    let status = unsafe { manager.authorizationStatus() };
    match status {
        CLAuthorizationStatus::AuthorizedAlways | CLAuthorizationStatus::AuthorizedWhenInUse => {
            LocationPermission::Granted
        }
        CLAuthorizationStatus::Denied | CLAuthorizationStatus::Restricted => {
            LocationPermission::Denied
        }
        _ => LocationPermission::NotAsked,
    }
}

fn location_to_fix(loc: &CLLocation) -> Option<LocationFix> {
    // SAFETY: immutable value getters on `CLLocation`.
    let (coord, h_acc, v_acc, altitude, course, speed, secs) = unsafe {
        (
            loc.coordinate(),
            loc.horizontalAccuracy(),
            loc.verticalAccuracy(),
            loc.altitude(),
            loc.course(),
            loc.speed(),
            loc.timestamp().timeIntervalSince1970(),
        )
    };
    if h_acc < 0.0 {
        return None;
    }
    let fix = LocationFix {
        latitude: coord.latitude,
        longitude: coord.longitude,
        horizontal_accuracy_m: h_acc.is_finite().then_some(h_acc as f32),
        altitude_m: (v_acc >= 0.0 && altitude.is_finite()).then_some(altitude),
        heading_deg: (course >= 0.0 && course.is_finite()).then_some(course as f32),
        speed_mps: (speed >= 0.0 && speed.is_finite()).then_some(speed as f32),
        timestamp_ms: if secs.is_finite() && secs >= 0.0 {
            (secs * 1_000.0) as u64
        } else {
            cranpose_services::unix_time_ms()
        },
    };
    fix.is_valid().then_some(fix)
}

struct AppleLocation;

impl LocationProvider for AppleLocation {
    fn available(&self) -> bool {
        // SAFETY: class-level query on Core Location.
        unsafe { CLLocationManager::locationServicesEnabled_class() }
    }

    fn permission(&self) -> LocationPermission {
        held().as_ref().map_or(LocationPermission::NotAsked, |h| {
            authorization_status(&h.manager)
        })
    }

    fn request_permission(&self) {
        DispatchQueue::main().exec_async(|| {
            if let Some(h) = held().as_ref() {
                // SAFETY: called on the main thread on the retained manager.
                unsafe {
                    h.manager.requestWhenInUseAuthorization();
                }
            }
        });
    }

    fn start(&self, accuracy: LocationAccuracy) -> Result<(), LocationError> {
        DispatchQueue::main().exec_async(move || {
            if let Some(h) = held().as_ref() {
                let desired = match accuracy {
                    LocationAccuracy::Fine => unsafe { kCLLocationAccuracyBest },
                    LocationAccuracy::Coarse => unsafe { kCLLocationAccuracyHundredMeters },
                };
                // SAFETY: called on the main thread on the retained manager.
                unsafe {
                    h.manager.setDesiredAccuracy(desired);
                    h.manager.startUpdatingLocation();
                }
            }
        });
        Ok(())
    }

    fn stop(&self) {
        DispatchQueue::main().exec_async(|| {
            if let Some(h) = held().as_ref() {
                // SAFETY: called on the main thread on the retained manager.
                unsafe {
                    h.manager.stopUpdatingLocation();
                }
            }
        });
    }
}
