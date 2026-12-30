//! Wall-clock, monotonic time, and local timezone services across platforms.
//!
//! Applications read timestamps through [`unix_time_ms`], [`unix_time_secs`],
//! [`monotonic_nanos`], [`local_utc_offset_secs`], and [`resolve_local_time`]
//! instead of calling `std::time` directly, so every target—including browsers
//! and CranOS—shares one injectable clock surface.

mod tzif;

use std::sync::{Arc, OnceLock};

use web_time::{Instant, SystemTime, UNIX_EPOCH};

use crate::registry::ServiceRegistry;

/// Platform source of wall-clock, monotonic timestamps, and local timezone offsets.
pub trait ClockProvider: Send + Sync {
    /// Current wall-clock time as milliseconds since the Unix epoch.
    fn unix_time_ms(&self) -> u64;

    /// Monotonically increasing nanoseconds from an arbitrary process origin.
    fn monotonic_nanos(&self) -> u64;

    /// Local UTC offset in seconds east of UTC at `unix_secs` (positive east,
    /// e.g. `+7200` for UTC+02:00; negative west, e.g. `-18000` for UTC-05:00).
    ///
    /// Returns `None` to fall back to the host controller or platform timezone.
    fn local_utc_offset_secs(&self, _unix_secs: i64) -> Option<i32> {
        None
    }
}

/// Shared handle to a [`ClockProvider`].
pub type ClockProviderRef = Arc<dyn ClockProvider>;

/// Result of resolving a local wall-clock timestamp (`local_secs`, seconds
/// since `1970-01-01T00:00:00` in the device's local timezone) to a UTC Unix
/// timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalTimeResolution {
    /// The local wall time maps to a single unambiguous UTC instant.
    Exact(i64),
    /// A daylight-saving fall-back repeats this wall time; both UTC instants
    /// map back to the same local wall time.
    Ambiguous {
        /// First (earlier) occurrence in UTC seconds.
        earlier: i64,
        /// Second (later) occurrence in UTC seconds.
        later: i64,
    },
    /// A daylight-saving spring-forward skips this wall time; `adjusted` is
    /// the UTC instant shifted forward across the gap.
    Skipped {
        /// Adjusted UTC instant in seconds.
        adjusted: i64,
    },
}

impl LocalTimeResolution {
    /// Best-effort UTC Unix timestamp in seconds: the exact instant when
    /// unambiguous, the earlier occurrence when ambiguous, or the
    /// forward-adjusted instant when skipped by a DST transition.
    #[must_use]
    pub const fn unix_secs(self) -> i64 {
        match self {
            Self::Exact(utc)
            | Self::Ambiguous { earlier: utc, .. }
            | Self::Skipped { adjusted: utc } => utc,
        }
    }
}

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

/// Local UTC offset in seconds east of UTC at `unix_secs`.
///
/// Positive values are east of UTC (`+7200` for `UTC+02:00`) and negative
/// values are west (`-18000` for `UTC-05:00`). Resolves daylight-saving rules
/// for the given instant on every supported platform, falling back to `0`
/// (UTC) when no timezone source is available.
pub fn local_utc_offset_secs(unix_secs: i64) -> i32 {
    if let Some(offset) = PLATFORM_CLOCK
        .get()
        .and_then(|provider| provider.local_utc_offset_secs(unix_secs))
    {
        return offset;
    }
    if let Some(offset) =
        crate::host_controller().and_then(|host| host.local_utc_offset_secs(unix_secs))
    {
        return offset;
    }
    platform_local_utc_offset_secs(unix_secs).unwrap_or(0)
}

/// Current local UTC offset in seconds east of UTC.
pub fn local_utc_offset_secs_now() -> i32 {
    let now = i64::try_from(unix_time_ms() / 1000).unwrap_or(i64::MAX);
    local_utc_offset_secs(now)
}

/// Converts a UTC Unix timestamp (`utc_secs`) into a local wall-clock timestamp
/// (seconds since `1970-01-01T00:00:00` in the device's local timezone).
pub fn utc_to_local_secs(utc_secs: i64) -> i64 {
    utc_secs.saturating_add(i64::from(local_utc_offset_secs(utc_secs)))
}

/// Resolves a local wall-clock timestamp (`local_secs`, seconds since
/// `1970-01-01T00:00:00` in the device's local timezone) into its UTC Unix
/// instant, reporting daylight-saving ambiguities and spring-forward gaps.
pub fn resolve_local_time(local_secs: i64) -> LocalTimeResolution {
    resolve_local_time_with(local_secs, local_utc_offset_secs)
}

/// Formats a UTC offset in seconds east of UTC as a standard label
/// (`"UTC"`, `"UTC+02:00"`, `"UTC-05:00"`, `"UTC+05:30"`).
#[must_use]
pub fn format_utc_offset(offset_secs: i32) -> String {
    if offset_secs == 0 {
        return "UTC".to_owned();
    }
    let sign = if offset_secs > 0 { '+' } else { '-' };
    let abs = offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let minutes = (abs % 3600) / 60;
    let seconds = abs % 60;
    if seconds == 0 {
        format!("UTC{sign}{hours:02}:{minutes:02}")
    } else {
        format!("UTC{sign}{hours:02}:{minutes:02}:{seconds:02}")
    }
}

fn resolve_local_time_with(local_secs: i64, offset_at: impl Fn(i64) -> i32) -> LocalTimeResolution {
    let off_before = offset_at(local_secs.saturating_sub(86_400));
    let off_mid = offset_at(local_secs);
    let off_after = offset_at(local_secs.saturating_add(86_400));

    let mut candidates = Vec::with_capacity(6);
    for off in [off_before, off_mid, off_after] {
        let utc = local_secs.saturating_sub(i64::from(off));
        candidates.push(utc);
        let refined = local_secs.saturating_sub(i64::from(offset_at(utc)));
        candidates.push(refined);
    }
    candidates.sort_unstable();
    candidates.dedup();

    let mut matches = candidates
        .into_iter()
        .filter(|&utc| utc.saturating_add(i64::from(offset_at(utc))) == local_secs);

    let Some(first) = matches.next() else {
        return LocalTimeResolution::Skipped {
            adjusted: local_secs.saturating_sub(i64::from(off_before)),
        };
    };
    match matches.last() {
        Some(later) => LocalTimeResolution::Ambiguous {
            earlier: first,
            later,
        },
        None => LocalTimeResolution::Exact(first),
    }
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

#[cfg(target_vendor = "apple")]
fn platform_local_utc_offset_secs(unix_secs: i64) -> Option<i32> {
    const APPLE_EPOCH_OFFSET: i64 = 978_307_200;
    let tz = objc2_core_foundation::CFTimeZone::system()?;
    let at = unix_secs.saturating_sub(APPLE_EPOCH_OFFSET) as f64;
    let secs = tz.seconds_from_gmt(at);
    if !secs.is_finite() {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "UTC offsets are bounded within +-24 hours"
    )]
    Some(secs.round() as i32)
}

#[cfg(target_os = "windows")]
fn platform_local_utc_offset_secs(unix_secs: i64) -> Option<i32> {
    const WINDOWS_EPOCH_OFFSET: i64 = 11_644_473_600;
    let filetime_100ns = unix_secs
        .checked_add(WINDOWS_EPOCH_OFFSET)?
        .checked_mul(10_000_000)?;
    let calendar = windows::Globalization::Calendar::new().ok()?;
    calendar
        .ChangeCalendarSystem(&windows::core::HSTRING::from("GregorianCalendar"))
        .ok()?;
    calendar
        .ChangeClock(&windows::core::HSTRING::from("24HourClock"))
        .ok()?;
    calendar
        .SetDateTime(windows::Foundation::DateTime {
            UniversalTime: filetime_100ns,
        })
        .ok()?;
    let local_secs = tzif::civil_to_unix_secs(
        i64::from(calendar.Year().ok()?),
        i64::from(calendar.Month().ok()?),
        i64::from(calendar.Day().ok()?),
        i64::from(calendar.Hour().ok()?),
        i64::from(calendar.Minute().ok()?),
        i64::from(calendar.Second().ok()?),
    )?;
    i32::try_from(local_secs.checked_sub(unix_secs)?).ok()
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    feature = "web-services"
))]
fn platform_local_utc_offset_secs(unix_secs: i64) -> Option<i32> {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(
        (unix_secs as f64) * 1000.0,
    ));
    let mins = date.get_timezone_offset();
    if !mins.is_finite() {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "UTC offsets are bounded within +-24 hours"
    )]
    Some(-(mins.round() as i32) * 60)
}

#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
fn platform_local_utc_offset_secs(unix_secs: i64) -> Option<i32> {
    tzif::resolve_unix_tz_offset(unix_secs)
}

// Android's host reads `android.icu.util.TimeZone`; CranOS and other targets
// supply an explicit `ClockProvider` or fall back to UTC.
#[cfg(not(any(
    target_vendor = "apple",
    target_os = "windows",
    all(
        target_arch = "wasm32",
        target_os = "unknown",
        feature = "web-services"
    ),
    all(unix, not(target_os = "android")),
)))]
fn platform_local_utc_offset_secs(_unix_secs: i64) -> Option<i32> {
    None
}

#[cfg(test)]
#[path = "tests/clock_tests.rs"]
mod tests;
