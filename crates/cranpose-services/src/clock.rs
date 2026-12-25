//! Wall-clock and monotonic time services across platforms.
//!
//! Applications read timestamps through [`unix_time_ms`], [`unix_time_secs`],
//! and [`monotonic_nanos`] instead of calling `std::time` directly, so every
//! target—including browsers and CranOS—shares one injectable clock surface.

use std::sync::{Arc, OnceLock};

use web_time::{Instant, SystemTime, UNIX_EPOCH};

use crate::registry::ServiceRegistry;

/// Platform source of wall-clock and monotonic timestamps.
pub trait ClockProvider: Send + Sync {
    /// Current wall-clock time as milliseconds since the Unix epoch.
    fn unix_time_ms(&self) -> u64;

    /// Monotonically increasing nanoseconds from an arbitrary process origin.
    fn monotonic_nanos(&self) -> u64;
}

/// Shared handle to a [`ClockProvider`].
pub type ClockProviderRef = Arc<dyn ClockProvider>;

static PLATFORM_CLOCK: ServiceRegistry<dyn ClockProvider> = ServiceRegistry::new();

/// Installs the platform clock provider, replacing any previous one.
pub fn set_platform_clock(provider: ClockProviderRef) {
    PLATFORM_CLOCK.set(provider);
}

/// Removes any installed platform clock provider (tests and teardown).
pub fn clear_platform_clock() {
    PLATFORM_CLOCK.clear();
}

/// Current wall-clock time in milliseconds since the Unix epoch.
pub fn unix_time_ms() -> u64 {
    if let Some(provider) = PLATFORM_CLOCK.get() {
        return provider.unix_time_ms();
    }
    default_unix_time_ms()
}

/// Current wall-clock time in seconds since the Unix epoch.
pub fn unix_time_secs() -> f64 {
    unix_time_ms() as f64 / 1000.0
}

/// Monotonically increasing nanoseconds since the clock's origin.
pub fn monotonic_nanos() -> u64 {
    if let Some(provider) = PLATFORM_CLOCK.get() {
        return provider.monotonic_nanos();
    }
    default_monotonic_nanos()
}

fn default_unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
        })
}

fn default_monotonic_nanos() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = ORIGIN.get_or_init(Instant::now);
    u64::try_from(origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
}
