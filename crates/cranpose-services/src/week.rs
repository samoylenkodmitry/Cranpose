//! The day the week starts on for the person who uses the device.
//!
//! The person's region decides it, or their own choice in the settings of
//! Android, iOS, macOS, watchOS and Windows. It does not follow the language of
//! the app: a calendar with English words starts on Monday in Germany.

use cranpose_core::{CompositionLocal, compositionLocalWithComputedDefaultOf};

use crate::{
    composition_locals::cached_local,
    host::{LifecycleEvent, LifecycleState},
    host_source::HostValue,
};

/// A day of the week, counted from Monday as ISO 8601 does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DayOfWeek {
    /// The first day of an ISO week.
    Monday,
    /// The second day of an ISO week.
    Tuesday,
    /// The third day of an ISO week.
    Wednesday,
    /// The fourth day of an ISO week.
    Thursday,
    /// The fifth day of an ISO week.
    Friday,
    /// The sixth day of an ISO week.
    Saturday,
    /// The last day of an ISO week.
    Sunday,
}

impl DayOfWeek {
    const ISO: [Self; 7] = [
        Self::Monday,
        Self::Tuesday,
        Self::Wednesday,
        Self::Thursday,
        Self::Friday,
        Self::Saturday,
        Self::Sunday,
    ];

    /// The day with the ISO 8601 number `number`: 1 for Monday through 7 for
    /// Sunday.
    pub fn from_iso_day_number(number: u8) -> Option<Self> {
        Self::ISO.get(usize::from(number.checked_sub(1)?)).copied()
    }

    /// 1 for Monday through 7 for Sunday, kotlinx-datetime's `isoDayNumber`.
    pub fn iso_day_number(self) -> u8 {
        self as u8 + 1
    }

    /// The day with the number that `java.util.Calendar` and `NSCalendar` give
    /// it: 1 for Sunday through 7 for Saturday.
    pub fn from_calendar_number(number: i32) -> Option<Self> {
        match u8::try_from(number).ok()? {
            1 => Some(Self::Sunday),
            number => {
                Self::from_iso_day_number(number.checked_sub(1)?).filter(|day| *day != Self::Sunday)
            }
        }
    }

    /// The day the week starts on in `region`, a country code of two letters
    /// such as `DE`, by the CLDR's week data. Monday in a region without an
    /// entry of its own.
    pub fn first_in_region(region: &str) -> Self {
        // CLDR 49, `weekData.firstDay`. A test of cranpose-localization
        // compares it with the data of ICU for each code.
        const SUNDAY: &str = "AG AS BD BR BS BT BW BZ CA CO DM DO ET GT GU HK HN ID IL IN IS JM \
            JP KE KH KR LA MH MM MO MT MX MZ NI NP PA PE PH PK PR PT PY SA SG SV TH TT TW UM US \
            VE VI WS YE ZA ZW";
        const SATURDAY: &str = "AF BH DJ DZ EG IQ IR JO KW LY OM QA SD SY";
        let listed = |list: &str| {
            list.split_ascii_whitespace()
                .any(|code| code.eq_ignore_ascii_case(region))
        };
        if listed(SUNDAY) {
            Self::Sunday
        } else if listed(SATURDAY) {
            Self::Saturday
        } else if region.eq_ignore_ascii_case("MV") {
            Self::Friday
        } else {
            Self::Monday
        }
    }
}

/// The day the week starts on for the person who uses the device: what the
/// host's [`HostController::first_day_of_week`](crate::HostController::first_day_of_week)
/// says, else the platform's setting, else the custom of the region that the
/// platform names. `None` where nothing tells the region.
///
/// Each call asks the platform. A composable reads
/// [`local_first_day_of_week`] instead.
pub fn first_day_of_week() -> Option<DayOfWeek> {
    crate::host_controller()
        .and_then(|host| host.first_day_of_week())
        .or_else(platform_first_day_of_week)
}

const FIRST_DAY: HostValue<Option<DayOfWeek>> = HostValue {
    sources: |thread| &thread.first_day_sources,
    read: first_day_of_week,
    after: first_day_after,
};

// The person changes the day in the settings of the system, so it can be
// another one when the app comes back. Android tells its host about the change.
fn first_day_after(event: LifecycleEvent) -> Option<Option<DayOfWeek>> {
    (cfg!(not(target_os = "android")) && event.to == LifecycleState::Resumed)
        .then(first_day_of_week)
}

/// The `CompositionLocal` carrying [`first_day_of_week`].
///
/// The first read in a runtime asks the platform. The platform is asked again
/// after a change of the configuration on Android, and elsewhere when the app
/// comes back to the foreground. A composable that reads the local composes
/// again when the day is another one. An app with a setting of its own provides
/// that day here.
pub fn local_first_day_of_week() -> CompositionLocal<Option<DayOfWeek>> {
    cached_local(
        |locals| &locals.first_day_of_week,
        || compositionLocalWithComputedDefaultOf(|_| FIRST_DAY.observed()),
    )
}

/// Asks the platform for the first day of the week again, where a composable
/// of this thread read [`local_first_day_of_week`]. A shell calls it when its
/// platform reports a new configuration.
pub fn refresh_first_day_of_week() {
    FIRST_DAY.refresh();
}

#[cfg(target_vendor = "apple")]
fn platform_first_day_of_week() -> Option<DayOfWeek> {
    let first = objc2_core_foundation::CFCalendar::current()?.first_weekday();
    DayOfWeek::from_calendar_number(i32::try_from(first).ok()?)
}

// Windows counts the days from 0 for Sunday.
#[cfg(target_os = "windows")]
fn platform_first_day_of_week() -> Option<DayOfWeek> {
    windows::System::UserProfile::GlobalizationPreferences::WeekStartsOn()
        .ok()
        .and_then(|day| DayOfWeek::from_calendar_number(day.0 + 1))
}

#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    feature = "web-services"
))]
fn platform_first_day_of_week() -> Option<DayOfWeek> {
    let tag = web_sys::window()?.navigator().language()?;
    browser_first_day_of_week(&tag).or_else(|| {
        let region = tag.split('-').skip(1).find(|part| part.len() == 2)?;
        Some(DayOfWeek::first_in_region(region))
    })
}

// `Intl.Locale.prototype.getWeekInfo`, which some browsers have as the
// property `weekInfo` and some lack.
#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    feature = "web-services"
))]
fn browser_first_day_of_week(tag: &str) -> Option<DayOfWeek> {
    use js_sys::{Array, Function, Reflect};
    use wasm_bindgen::{JsCast, JsValue};

    let read = |target: &JsValue, name: &str| Reflect::get(target, &name.into()).ok();
    let locale_type: Function = read(&read(&js_sys::global(), "Intl")?, "Locale")?
        .dyn_into()
        .ok()?;
    let locale: JsValue = Reflect::construct(&locale_type, &Array::of1(&tag.into())).ok()?;
    let week = match read(&locale, "getWeekInfo")?.dyn_into::<Function>() {
        Ok(week_info) => week_info.call0(&locale).ok()?,
        Err(_) => read(&locale, "weekInfo")?,
    };
    // 1 for Monday through 7 for Sunday.
    let first = read(&week, "firstDay")?.as_f64()?;
    DayOfWeek::from_iso_day_number(first as u8)
}

// The region of the locale that formats dates.
#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
#[expect(
    clippy::disallowed_methods,
    reason = "the locale is in the environment"
)]
fn platform_first_day_of_week() -> Option<DayOfWeek> {
    let locale = ["LC_ALL", "LC_TIME", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())?;
    posix_region(&locale).map(DayOfWeek::first_in_region)
}

// `DE` of `de_DE.UTF-8@euro`; none in `C` and `POSIX`.
#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
fn posix_region(locale: &str) -> Option<&str> {
    let (_, rest) = locale.split_once('_')?;
    rest.split(['.', '@'])
        .next()
        .filter(|region| region.len() == 2)
}

// Android's host asks its calendar; no other platform here knows a region.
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
fn platform_first_day_of_week() -> Option<DayOfWeek> {
    None
}
