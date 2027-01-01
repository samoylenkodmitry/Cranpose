//! The device's geographic position, from the platform's location provider.
//!
//! Two things about location are the framework's to get right, because an
//! application that gets them wrong is one a store can refuse:
//!
//! **Nothing happens unless the application asks.** The permission is in the
//! build only when the build script declares
//! `cranpose_capabilities::Use::location`, and the person is asked only when
//! the application calls [`request_location_permission`]. Observing the
//! reading never prompts: an application that has not asked, or was told no,
//! sees [`LocationStatus::NeedsPermission`] or [`LocationStatus::Denied`] and
//! decides for itself what to say.
//!
//! **Location hardware runs only while something reads it.**
//! [`rememberLocation`] starts updates when it enters the composition active
//! and stops them when it leaves or turns inactive, so a screen that is not
//! sharing or displaying position does not spend the battery or keep the
//! platform location indicator lit.

use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicUsize, Ordering},
};

use cranpose_core::{ProcessIds, State, rememberEventStream};

use crate::registry::ServiceRegistry;

/// Whether the application may read the device's location.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LocationPermission {
    /// The person has not been asked, or the answer is not known yet.
    #[default]
    NotAsked,
    /// The person allowed location access.
    Granted,
    /// The person refused location access.
    Denied,
}

/// Requested precision for location updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LocationAccuracy {
    /// Approximate city/neighborhood position with lower power draw.
    #[default]
    Coarse,
    /// Best available GPS/fused position (for live sharing or navigation).
    Fine,
}

/// What the platform location provider is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LocationStatus {
    /// This platform has no location provider, or the build did not declare
    /// `Use::location`.
    #[default]
    Unavailable,
    /// Location hardware is available, and the person has not been asked yet.
    NeedsPermission,
    /// The person refused location access.
    Denied,
    /// Permitted, and not currently tracking.
    Idle,
    /// Tracking is active, waiting for the first valid fix.
    Acquiring,
    /// Tracking is active, and [`LocationReading::fix`] holds the latest fix.
    Live,
}

/// A single geographic coordinate fix reported by the device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocationFix {
    /// WGS84 latitude in degrees (`-90.0..=90.0`).
    pub latitude: f64,
    /// WGS84 longitude in degrees (`-180.0..=180.0`).
    pub longitude: f64,
    /// Estimated horizontal accuracy radius in meters, if reported.
    pub horizontal_accuracy_m: Option<f32>,
    /// Altitude above sea level in meters, if reported.
    pub altitude_m: Option<f64>,
    /// Bearing/heading in degrees clockwise from true north (`0.0..360.0`), if reported.
    pub heading_deg: Option<f32>,
    /// Ground speed in meters per second, if reported.
    pub speed_mps: Option<f32>,
    /// Unix timestamp in milliseconds when the fix was captured.
    pub timestamp_ms: u64,
}

impl LocationFix {
    /// Returns whether this fix has finite coordinates within valid WGS84 bounds.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.latitude.is_finite()
            && self.longitude.is_finite()
            && (-90.0..=90.0).contains(&self.latitude)
            && (-180.0..=180.0).contains(&self.longitude)
    }
}

/// The latest state and optional coordinate fix from the location service.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LocationReading {
    /// Current lifecycle state of the provider.
    pub status: LocationStatus,
    /// Latest coordinate fix while [`status`](Self::status) is [`LocationStatus::Live`].
    pub fix: Option<LocationFix>,
}

impl LocationReading {
    /// Returns the fix only when [`status`](Self::status) is [`LocationStatus::Live`] and
    /// coordinates are finite and within WGS84 bounds.
    #[must_use]
    pub fn live_fix(&self) -> Option<LocationFix> {
        match self.status {
            LocationStatus::Live => self.fix.filter(LocationFix::is_valid),
            _ => None,
        }
    }
}

/// Why location tracking could not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationError {
    /// The device has no location provider, or the build did not declare the service.
    Unavailable,
    /// The application does not hold location permission yet.
    NotPermitted,
    /// The platform failed to start updates. The text describes the cause.
    Failed(String),
}

/// A platform's location provider.
pub trait LocationProvider: Send + Sync {
    /// Whether this device can supply location fixes for the application.
    fn available(&self) -> bool;
    /// Current permission state for location reads.
    fn permission(&self) -> LocationPermission;
    /// Asks the person for location permission once per call; the answer
    /// arrives through [`publish_location_permission`].
    fn request_permission(&self);
    /// Starts or updates location delivery at `accuracy`. Fixes arrive through
    /// [`publish_location`].
    fn start(&self, accuracy: LocationAccuracy) -> Result<(), LocationError>;
    /// Stops location delivery.
    fn stop(&self);
}

/// Shared handle to a [`LocationProvider`].
pub type LocationProviderRef = Arc<dyn LocationProvider>;

static PLATFORM_LOCATION: ServiceRegistry<dyn LocationProvider> =
    ServiceRegistry::declared("Use::location(\"...\")");

fn provider() -> Option<LocationProviderRef> {
    if let Some(installed) = PLATFORM_LOCATION.get() {
        return Some(installed);
    }
    #[cfg(all(target_arch = "wasm32", feature = "web-services"))]
    {
        if let Some(web_provider) = crate::web::location::provider() {
            PLATFORM_LOCATION.set(Arc::clone(&web_provider));
            return Some(web_provider);
        }
    }
    None
}

/// Installs the platform location provider, replacing any previous one.
pub fn set_platform_location(provider: LocationProviderRef) {
    PLATFORM_LOCATION.set(provider);
    if READERS.load(Ordering::Acquire) > 0 {
        start_for_readers();
    } else {
        publish_location(resting_reading());
    }
}

/// Removes the platform location provider (tests and teardown).
pub fn clear_platform_location() {
    if let Some(existing) = PLATFORM_LOCATION.get() {
        existing.stop();
    }
    PLATFORM_LOCATION.clear();
    READERS.store(0, Ordering::Release);
    FINE_READERS.store(0, Ordering::Release);
    publish_location(LocationReading::default());
}

/// Whether this device can provide location fixes for this application at all.
#[must_use]
pub fn location_available() -> bool {
    provider().is_some_and(|p| p.available())
}

/// Whether the application may read the device's location.
#[must_use]
pub fn location_permission() -> LocationPermission {
    provider()
        .filter(|p| p.available())
        .map_or(LocationPermission::Denied, |p| p.permission())
}

/// Asks the person for location permission. The only call in the framework
/// that prompts; a no-op where location is unavailable or already granted.
pub fn request_location_permission() {
    if let Some(p) = provider().filter(|p| p.available())
        && p.permission() != LocationPermission::Granted
    {
        p.request_permission();
    }
}

fn desired_accuracy() -> LocationAccuracy {
    if FINE_READERS.load(Ordering::Acquire) > 0 {
        LocationAccuracy::Fine
    } else {
        LocationAccuracy::Coarse
    }
}

fn resting_reading() -> LocationReading {
    let status = match provider().filter(|p| p.available()) {
        None => LocationStatus::Unavailable,
        Some(p) => match p.permission() {
            LocationPermission::Granted => LocationStatus::Idle,
            LocationPermission::Denied => LocationStatus::Denied,
            LocationPermission::NotAsked => LocationStatus::NeedsPermission,
        },
    };
    LocationReading { status, fix: None }
}

type Observer = Arc<dyn Fn(LocationReading) + Send + Sync>;

static NEXT_OBSERVER: ProcessIds = ProcessIds::starting_at(1);
static READERS: AtomicUsize = AtomicUsize::new(0);
static FINE_READERS: AtomicUsize = AtomicUsize::new(0);

fn slot() -> &'static Mutex<LocationReading> {
    static SLOT: OnceLock<Mutex<LocationReading>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(LocationReading::default()))
}

fn observers() -> &'static Mutex<Vec<(u64, Observer)>> {
    static OBSERVERS: OnceLock<Mutex<Vec<(u64, Observer)>>> = OnceLock::new();
    OBSERVERS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Returns the latest location reading.
#[must_use]
pub fn location() -> LocationReading {
    slot().lock().map_or_default(|reading| *reading)
}

/// Publishes a location reading. Backends call this from whichever thread the
/// platform delivers updates on. Invalid coordinates are dropped to
/// [`LocationStatus::Acquiring`].
pub fn publish_location(mut reading: LocationReading) {
    if reading.status == LocationStatus::Live && reading.fix.is_none_or(|fix| !fix.is_valid()) {
        reading = LocationReading {
            status: LocationStatus::Acquiring,
            fix: None,
        };
    }
    {
        let Ok(mut current) = slot().lock() else {
            return;
        };
        if *current == reading {
            return;
        }
        *current = reading;
    }
    let listeners: Vec<Observer> = observers()
        .lock()
        .map_or_default(|list| list.iter().map(|(_, o)| Arc::clone(o)).collect());
    for observer in listeners {
        observer(reading);
    }
}

/// Publishes the person's permission answer. Backends call this when the
/// permission prompt closes; an active reader starts location updates right away.
pub fn publish_location_permission(granted: bool) {
    if granted && READERS.load(Ordering::Acquire) > 0 {
        start_for_readers();
    } else {
        if !granted && let Some(p) = provider() {
            p.stop();
        }
        publish_location(resting_reading());
    }
}

fn start_for_readers() {
    let Some(p) = provider().filter(|p| p.available()) else {
        publish_location(LocationReading::default());
        return;
    };
    if p.permission() != LocationPermission::Granted {
        publish_location(resting_reading());
        return;
    }
    let current = location();
    if current.status != LocationStatus::Live {
        publish_location(LocationReading {
            status: LocationStatus::Acquiring,
            fix: None,
        });
    }
    if let Err(error) = p.start(desired_accuracy()) {
        log::warn!("cranpose: the location provider did not start: {error:?}");
        publish_location(resting_reading());
    }
}

/// Registration that keeps an observer, and while active, the location provider.
pub struct LocationReader {
    id: u64,
    reading: bool,
    fine: bool,
}

impl Drop for LocationReader {
    fn drop(&mut self) {
        if let Ok(mut list) = observers().lock() {
            list.retain(|(id, _)| *id != self.id);
        }
        if !self.reading {
            return;
        }
        let prev_fine = if self.fine {
            FINE_READERS.fetch_sub(1, Ordering::AcqRel)
        } else {
            FINE_READERS.load(Ordering::Acquire)
        };
        if READERS.fetch_sub(1, Ordering::AcqRel) == 1 {
            if let Some(p) = provider() {
                p.stop();
            }
            publish_location(resting_reading());
        } else if self.fine
            && prev_fine == 1
            && let Some(p) = provider()
                .filter(|p| p.available() && p.permission() == LocationPermission::Granted)
        {
            let _ = p.start(LocationAccuracy::Coarse);
        }
    }
}

/// Registers `observer` for location readings, delivering the current reading
/// immediately. With `Some(accuracy)`, location updates run while this
/// registration lives — if permitted; this never prompts. With `None`, the
/// observer watches status changes without starting location hardware.
pub fn observe_location(
    accuracy: Option<LocationAccuracy>,
    observer: impl Fn(LocationReading) + Send + Sync + 'static,
) -> LocationReader {
    let id = NEXT_OBSERVER.next();
    let observer: Observer = Arc::new(observer);
    if let Ok(mut list) = observers().lock() {
        list.push((id, Arc::clone(&observer)));
    }
    let active = accuracy.is_some();
    let fine = accuracy == Some(LocationAccuracy::Fine);
    if active {
        let prev_fine = if fine {
            FINE_READERS.fetch_add(1, Ordering::AcqRel)
        } else {
            FINE_READERS.load(Ordering::Acquire)
        };
        let prev_readers = READERS.fetch_add(1, Ordering::AcqRel);
        if prev_readers == 0 || (fine && prev_fine == 0) {
            start_for_readers();
        }
    } else if location().status == LocationStatus::Unavailable {
        let resting = resting_reading();
        if resting.status != LocationStatus::Unavailable {
            publish_location(resting);
        }
    }
    observer(location());
    LocationReader {
        id,
        reading: active,
        fine,
    }
}

/// The device's location, observed while this call remains in composition.
/// Pass `Some(accuracy)` to run location updates at that accuracy while
/// permitted, or `None` to observe status passively without starting hardware.
/// This never prompts — call [`request_location_permission`] for that.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[track_caller]
pub fn rememberLocation(accuracy: Option<LocationAccuracy>) -> State<LocationReading> {
    let updates = rememberEventStream(accuracy, move |sender| {
        observe_location(accuracy, move |reading| sender.send(reading))
    });
    cranpose_core::collectAsState(updates, (), location())
}

#[cfg(test)]
#[path = "tests/location_tests.rs"]
mod tests;
