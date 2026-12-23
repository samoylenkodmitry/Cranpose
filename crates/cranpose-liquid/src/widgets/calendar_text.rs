//! The words of a calendar and the day its weeks start on.

use cranpose_macros::composable;
use cranpose_services::{DayOfWeek, local_first_day_of_week};

use super::date_picker::CalendarDate;

const ENGLISH_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const ENGLISH_WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const ENGLISH_LONG_WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

// The words are in the app's language when the `localization-formatting`
// feature is on and in English otherwise.
#[derive(Clone)]
pub(super) struct CalendarText {
    // 1 for Monday through 7 for Sunday.
    pub(super) first_weekday: u8,
    #[cfg(feature = "localization-formatting")]
    formatters: Option<std::rc::Rc<cranpose_ui::localization::LocaleFormatters>>,
}

// One provider keeps one set of formatters for its language.
impl PartialEq for CalendarText {
    fn eq(&self, other: &Self) -> bool {
        #[cfg(feature = "localization-formatting")]
        let same_words = match (&self.formatters, &other.formatters) {
            (Some(own), Some(other)) => std::rc::Rc::ptr_eq(own, other),
            (None, None) => true,
            _ => false,
        };
        #[cfg(not(feature = "localization-formatting"))]
        let same_words = true;
        same_words && self.first_weekday == other.first_weekday
    }
}

// The week starts on the day of the person's own calendar. Where the platform
// names none, the region of the app's language decides.
#[expect(non_snake_case, reason = "names follow Compose's casing")]
#[composable]
pub(super) fn rememberCalendarText() -> CalendarText {
    let first_day = local_first_day_of_week()
        .current()
        .unwrap_or_else(|| DayOfWeek::first_in_region(&language_region()));
    CalendarText {
        first_weekday: first_day.iso_day_number(),
        #[cfg(feature = "localization-formatting")]
        formatters: cranpose_ui::localization::local_formatters().ok(),
    }
}

// The region of the app's language, or of the English that the controls speak
// without one.
#[composable]
fn language_region() -> String {
    #[cfg(feature = "localization")]
    if let Some(region) = cranpose_ui::localization::local_translator()
        .current()
        .and_then(|translator| translator.formatting_locale().region())
    {
        return region;
    }
    "US".to_owned()
}

impl CalendarText {
    pub(super) fn month_title(&self, (year, month): (i32, u8)) -> String {
        #[cfg(feature = "localization-formatting")]
        if let Some(title) = self
            .formatters
            .as_deref()
            .and_then(|formatters| formatters.format_year_month(year, month).ok())
        {
            return title;
        }
        format!("{} {year}", ENGLISH_MONTHS[usize::from(month - 1)])
    }

    // The twelve months, each named by itself.
    pub(super) fn months(&self) -> Vec<String> {
        #[cfg(feature = "localization-formatting")]
        if let Some(names) = self
            .formatters
            .as_deref()
            .and_then(|formatters| formatters.month_names().ok())
        {
            return names;
        }
        ENGLISH_MONTHS.map(str::to_owned).to_vec()
    }

    // The short names of the weekdays in capitals, from the first of the week.
    pub(super) fn weekdays(&self) -> Vec<String> {
        (0..7)
            .map(|column| {
                // A week of 2024-01-01 (a Monday) through 2024-01-07.
                let day = 1 + (self.first_weekday - 1 + column) % 7;
                self.weekday(CalendarDate {
                    year: 2024,
                    month: 1,
                    day,
                })
                .to_uppercase()
            })
            .collect()
    }

    fn weekday(&self, date: CalendarDate) -> String {
        #[cfg(feature = "localization-formatting")]
        if let Some(name) = self.formatters.as_deref().and_then(|formatters| {
            formatters
                .format_weekday(date.year, date.month, date.day)
                .ok()
        }) {
            return name;
        }
        ENGLISH_WEEKDAYS[usize::from(date.weekday() - 1)].to_owned()
    }

    // The date in full, as a reader reads a day.
    pub(super) fn long_date(&self, date: CalendarDate) -> String {
        #[cfg(feature = "localization-formatting")]
        if let Some(text) = self.formatters.as_deref().and_then(|formatters| {
            formatters
                .format_long_date(date.year, date.month, date.day)
                .ok()
        }) {
            return text;
        }
        format!(
            "{}, {} {}, {}",
            ENGLISH_LONG_WEEKDAYS[usize::from(date.weekday() - 1)],
            ENGLISH_MONTHS[usize::from(date.month - 1)],
            date.day,
            date.year
        )
    }
}
