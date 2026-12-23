#![cfg(feature = "formatting")]

use cranpose_localization::{FormatError, Locale, LocaleFormatters};
use cranpose_services::DayOfWeek;
use icu_calendar::week::{WeekInformation, WeekPreferences};

fn formatters(locale: &str) -> LocaleFormatters {
    LocaleFormatters::new(&Locale::parse(locale).expect("valid locale")).expect("compiled ICU data")
}

#[test]
fn formats_month_year_in_the_explicit_locale() {
    assert_eq!(
        formatters("en-US")
            .format_year_month(2024, 12)
            .expect("formatting"),
        "December 2024"
    );
    assert_eq!(
        formatters("fr-FR")
            .format_year_month(2024, 12)
            .expect("formatting"),
        "décembre 2024"
    );
    assert_eq!(
        formatters("ru-RU")
            .format_year_month(2024, 12)
            .expect("formatting"),
        "декабрь 2024\u{202f}г."
    );
}

#[test]
fn formats_dates_and_numbers_using_locale_conventions() {
    let us = formatters("en-US");
    assert_eq!(
        us.format_date(2024, 12, 3).expect("formatting"),
        "Dec 3, 2024"
    );
    assert_eq!(
        us.format_decimal(12_345.5, 2).expect("formatting"),
        "12,345.50"
    );

    let french = formatters("fr-FR");
    assert_eq!(
        french.format_decimal(12_345.5, 2).expect("formatting"),
        "12\u{202f}345,50"
    );
}

#[test]
fn formats_percent_ratios_and_currency_without_converting_amounts() {
    let us = formatters("en-US");
    assert_eq!(us.format_percent(0.125, 1).expect("formatting"), "12.5%");
    assert_eq!(
        us.format_currency(12_345.67, "EUR").expect("formatting"),
        "€12,345.67"
    );

    let french = formatters("fr-FR");
    assert_eq!(
        french
            .format_currency(12_345.67, "EUR")
            .expect("formatting"),
        "12\u{202f}345,67\u{a0}€"
    );
}

#[test]
fn invalid_dates_numbers_and_currency_codes_are_reported() {
    let formatters = formatters("en-US");
    assert!(matches!(
        formatters.format_date(2024, 2, 30),
        Err(FormatError::InvalidDate { .. })
    ));
    assert!(matches!(
        formatters.format_decimal(f64::NAN, 2),
        Err(FormatError::InvalidNumber)
    ));
    assert!(matches!(
        formatters.format_percent(f64::INFINITY, 1),
        Err(FormatError::InvalidNumber)
    ));
    assert!(matches!(
        formatters.format_currency(1.0, "usd"),
        Err(FormatError::InvalidCurrency(_))
    ));
}

#[test]
fn the_service_s_first_day_of_each_region_is_the_one_of_icu() {
    let letters = || (b'A'..=b'Z').map(char::from);
    let differing: Vec<String> = letters()
        .flat_map(|first| letters().map(move |second| format!("{first}{second}")))
        .filter(|region| {
            let locale = format!("en-{region}").parse::<icu_locale::Locale>();
            let week = WeekInformation::try_new(WeekPreferences::from(&locale.expect("locale")));
            let icu = week.expect("compiled ICU data").first_weekday as u8;
            DayOfWeek::first_in_region(region).iso_day_number() != icu
        })
        .collect();
    assert!(differing.is_empty(), "{differing:?}");
}

#[test]
fn names_the_months_as_they_stand_alone() {
    let names = formatters("en-US").month_names().expect("formatting");
    assert_eq!(names.len(), 12);
    assert_eq!(
        (names[0].as_str(), names[11].as_str()),
        ("January", "December")
    );
    // Not "января", which a date takes.
    let russian = formatters("ru").month_names().expect("formatting");
    assert_eq!(russian[0], "январь");
}

#[test]
fn names_a_weekday_and_reads_a_date_in_full() {
    let english = formatters("en-US");
    assert_eq!(
        english.format_weekday(2026, 10, 14).expect("formatting"),
        "Wed"
    );
    assert_eq!(
        english.format_long_date(2026, 10, 14).expect("formatting"),
        "Wednesday, October 14, 2026"
    );
    assert!(english.format_weekday(2026, 2, 30).is_err());
}

#[test]
fn reads_a_time_on_the_locale_s_clock() {
    let english = formatters("en-US");
    assert!(!english.uses_24_hour_clock());
    assert_eq!(
        english.format_time(21, 5).expect("formatting"),
        "9:05\u{202f}PM"
    );
    assert_eq!(english.day_periods().expect("formatting"), ["AM", "PM"]);
    let german = formatters("de-DE");
    assert!(german.uses_24_hour_clock());
    assert_eq!(german.format_time(21, 5).expect("formatting"), "21:05");
    let korean = formatters("ko-KR");
    assert_eq!(korean.day_periods().expect("formatting"), ["오전", "오후"]);
    assert!(english.format_time(24, 0).is_err());
}
