//! `LiquidDatePicker` and its calendar: dates and weekdays match the
//! Gregorian calendar, a tap picks a day, the month buttons and the wheels
//! under the title turn the month, the week starts on the first day of the
//! person's own calendar, and a reader hears each day as its full date and
//! whether it is picked.

use std::sync::{
    Arc,
    atomic::{AtomicI32, AtomicUsize, Ordering},
};

use cranpose_core::CompositionLocalProvider;
use cranpose_liquid::prelude::*;
use cranpose_services::{
    DayOfWeek, HostController, PlatformDirectories, clear_host_controller, local_first_day_of_week,
    refresh_first_day_of_week, set_host_controller,
};
use cranpose_testing::{
    RobotTestRule, TestRenderer, create_headless_robot_test, placed_semantics_from_shell,
};
use cranpose_ui::{Modifier, widgets::Text};

fn date(year: i32, month: u8, day: u8) -> CalendarDate {
    CalendarDate::new(year, month, day).expect("a valid date")
}

#[test]
fn dates_and_weekdays_follow_the_gregorian_calendar() {
    assert_eq!(CalendarDate::from_unix_days(0), date(1970, 1, 1));
    assert_eq!(CalendarDate::from_unix_days(-1), date(1969, 12, 31));
    assert_eq!(CalendarDate::from_unix_days(11_017), date(2000, 3, 1));
    assert_eq!(CalendarDate::from_unix_days(20_740), date(2026, 10, 14));
    assert_eq!(date(2026, 10, 14).weekday(), 3, "a Wednesday");
    assert_eq!(date(2000, 1, 1).weekday(), 6, "a Saturday");
    assert_eq!(date(1970, 1, 1).weekday(), 4, "a Thursday");
    assert_eq!(days_in_month(2024, 2), 29);
    assert_eq!(days_in_month(1900, 2), 28);
    assert_eq!(days_in_month(2000, 2), 29);
    assert_eq!(CalendarDate::new(2026, 2, 29), None);
    assert_eq!(CalendarDate::new(2026, 13, 1), None);
}

#[test]
fn picked_dates_convert_to_unix_days_across_leap_centuries_and_the_epoch() {
    for (day, expected) in [
        (date(1900, 3, 1), -25_508),
        (date(1969, 12, 31), -1),
        (date(1970, 1, 1), 0),
        (date(2000, 2, 29), 11_016),
        (date(2026, 10, 14), 20_740),
    ] {
        assert_eq!(day.unix_days(), expected);
    }
    for day in [
        date(i32::MIN, 1, 1),
        date(-400, 2, 29),
        date(0, 2, 29),
        date(i32::MAX, 12, 31),
    ] {
        assert_eq!(CalendarDate::from_unix_days(day.unix_days()), day);
        assert!((1..=7).contains(&day.weekday()));
    }
}

const TODAY: CalendarDate = CalendarDate {
    year: 2026,
    month: 10,
    day: 14,
};

// The host of a person whose calendar numbers the first day of the week
// `first_day`, and the count of the questions about it.
struct Host {
    first_day: AtomicI32,
    questions: AtomicUsize,
}

impl HostController for Host {
    fn set_keep_screen_on(&self, _: bool) {}
    fn platform_directories(&self) -> Option<PlatformDirectories> {
        None
    }
    fn exit(&self) {}
    fn background(&self) {}
    fn first_day_of_week(&self) -> Option<DayOfWeek> {
        self.questions.fetch_add(1, Ordering::Relaxed);
        DayOfWeek::from_calendar_number(self.first_day.load(Ordering::Relaxed))
    }
}

struct Screen {
    robot: RobotTestRule<TestRenderer>,
    state: std::rc::Rc<std::cell::Cell<Option<LiquidDatePickerState>>>,
}

// A picker whose platform names the first day of the week `first_day`.
fn screen(first_day: Option<DayOfWeek>) -> Screen {
    let state: std::rc::Rc<std::cell::Cell<Option<LiquidDatePickerState>>> = std::rc::Rc::default();
    let captured = std::rc::Rc::clone(&state);
    let mut robot = create_headless_robot_test(360, 480, move || {
        let captured = std::rc::Rc::clone(&captured);
        LiquidTheme(LiquidThemeSpec::default(), move || {
            let picker = rememberLiquidDatePickerState(None, TODAY);
            captured.set(Some(picker));
            CompositionLocalProvider([local_first_day_of_week().provides(first_day)], move || {
                LiquidDatePicker(picker, TODAY, Modifier::empty().fill_max_width());
            });
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    Screen { robot, state }
}

impl Screen {
    fn state(&self) -> LiquidDatePickerState {
        self.state.get().expect("composed")
    }

    /// Taps the control a reader names `label`.
    fn tap(&mut self, label: &str) {
        let tree = placed_semantics_from_shell(self.robot.shell_mut()).expect("semantics");
        let bounds = tree
            .flatten()
            .into_iter()
            .find(|node| node.label.as_deref() == Some(label))
            .unwrap_or_else(|| panic!("a control named {label}"))
            .target_bounds();
        self.robot.click_at(
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        );
    }

    fn picked(&mut self) -> Vec<String> {
        let tree = placed_semantics_from_shell(self.robot.shell_mut()).expect("semantics");
        tree.flatten()
            .into_iter()
            .filter(|node| node.selected == Some(true))
            .filter_map(|node| node.label.clone())
            .collect()
    }
}

#[test]
fn a_tap_picks_the_day_and_a_reader_hears_it_picked() {
    let mut screen = screen(None);
    assert!(screen.robot.find_by_text("October 2026").exists());
    assert!(screen.picked().is_empty());
    screen.tap("Tuesday, October 20, 2026");
    assert_eq!(screen.state().selected(), Some(date(2026, 10, 20)));
    assert_eq!(screen.picked(), ["Tuesday, October 20, 2026"]);
}

#[test]
fn decorated_days_update_with_selection_and_month_without_losing_the_date_label() {
    let mut robot = create_headless_robot_test(320, 480, || {
        LiquidTheme(LiquidThemeSpec::default(), || {
            let state = rememberLiquidDatePickerState(None, TODAY);
            CompositionLocalProvider(
                [local_first_day_of_week().provides(Some(DayOfWeek::Monday))],
                move || {
                    LiquidDatePickerWithDayContent(
                        state,
                        TODAY,
                        Modifier::empty().fill_max_width(),
                        |day, selected| {
                            if day == TODAY {
                                Text(
                                    if selected { "picked" } else { "mark" },
                                    Modifier::empty().hide_from_accessibility(),
                                    Default::default(),
                                );
                            }
                        },
                    );
                },
            );
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    assert!(robot.find_by_text("mark").exists());
    let label = "Wednesday, October 14, 2026";
    let (x, y) = day_center(&mut robot, label);
    robot.click_at(x, y);
    robot.wait_for_idle();
    assert!(robot.find_by_text("picked").exists());
    assert_eq!(crate::reader::node(&mut robot, label).selected, Some(true));
    let (x, y) = day_center(&mut robot, "Next month");
    robot.click_at(x, y);
    robot.wait_for_idle();
    assert!(robot.find_by_text("November 2026").exists());
    assert!(!robot.find_by_text("picked").exists());
    assert!(!robot.find_by_text("mark").exists());
}

#[test]
fn the_month_buttons_turn_the_month() {
    let mut screen = screen(None);
    screen.tap("Next month");
    assert_eq!(screen.state().displayed_month(), (2026, 11));
    assert!(screen.robot.find_by_text("November 2026").exists());
    screen.tap("Previous month");
    screen.tap("Previous month");
    assert_eq!(screen.state().displayed_month(), (2026, 9));
    screen.tap("Wednesday, September 30, 2026");
    assert_eq!(screen.state().selected(), Some(date(2026, 9, 30)));
}

// The names over the columns, from the leading one.
fn column_names(robot: &mut RobotTestRule<TestRenderer>, names: [&str; 7]) -> Vec<String> {
    let mut found: Vec<(f32, String)> = robot
        .get_all_rects()
        .into_iter()
        .filter_map(|(rect, text)| {
            text.filter(|text| names.contains(&text.as_str()))
                .map(|text| (rect.x, text))
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|(_, name)| name).collect()
}

const CAPITALS: [&str; 7] = ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"];

// The middle of the day a reader names `label`.
fn day_center(robot: &mut RobotTestRule<TestRenderer>, label: &str) -> (f32, f32) {
    let bounds = crate::reader::node(robot, label).target_bounds();
    (
        bounds.x + bounds.width / 2.0,
        bounds.y + bounds.height / 2.0,
    )
}

#[test]
fn an_english_week_starts_on_the_first_day_of_the_person_s_calendar() {
    // October 1, 2026 is a Thursday.
    for (day, first, thursday) in [
        (Some(DayOfWeek::Monday), "MON", 3.0),
        (Some(DayOfWeek::Saturday), "SAT", 5.0),
        (Some(DayOfWeek::Sunday), "SUN", 4.0),
        (None, "SUN", 4.0),
    ] {
        let mut screen = screen(day);
        let names = column_names(&mut screen.robot, CAPITALS);
        assert_eq!(names.len(), 7);
        assert_eq!(names[0], first);
        let (x, _) = day_center(&mut screen.robot, "Thursday, October 1, 2026");
        let margin = 29.0 / 3.0;
        let column = (x - margin) / ((360.0 - 2.0 * margin) / 7.0);
        assert!(
            (column - thursday - 0.5).abs() < 0.05,
            "{day:?}: the first of the month stands under its weekday: {column}"
        );
    }
}

// The process has one host. No other test reads the platform's first day.
#[test]
fn an_open_calendar_follows_the_platform_and_asks_it_once_for_each_configuration() {
    let host = Arc::new(Host {
        first_day: AtomicI32::new(2),
        questions: AtomicUsize::new(0),
    });
    set_host_controller(Arc::clone(&host) as Arc<dyn HostController>);
    let mut robot = create_headless_robot_test(360, 480, move || {
        LiquidTheme(LiquidThemeSpec::default(), move || {
            let picker = rememberLiquidDatePickerState(None, TODAY);
            LiquidDatePicker(picker, TODAY, Modifier::empty().fill_max_width());
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    assert_eq!(column_names(&mut robot, CAPITALS)[0], "MON");
    let next = crate::reader::node(&mut robot, "Next month").target_bounds();
    robot.click_at(next.x + next.width / 2.0, next.y + next.height / 2.0);
    robot.wait_for_motion();
    assert!(robot.find_by_text("November 2026").exists());
    assert_eq!(host.questions.load(Ordering::Relaxed), 1);

    host.first_day.store(7, Ordering::Relaxed);
    refresh_first_day_of_week();
    robot.wait_for_idle();
    assert_eq!(column_names(&mut robot, CAPITALS)[0], "SAT");
    assert_eq!(host.questions.load(Ordering::Relaxed), 2);
    clear_host_controller();
}

#[test]
fn the_weeks_stand_a_native_pitch_apart() {
    let mut screen = screen(None);
    let (_, first) = day_center(&mut screen.robot, "Thursday, October 1, 2026");
    let (_, last) = day_center(&mut screen.robot, "Thursday, October 29, 2026");
    let pitch = (last - first) / 4.0;
    // This window has one pixel to a point, on which each week starts.
    assert!((pitch - 133.0 / 3.0).abs() < 0.5, "{pitch}");
}

#[test]
fn the_title_opens_wheels_that_turn_the_month() {
    let mut screen = screen(None);
    screen.tap("October 2026");
    screen.robot.wait_for_motion();
    let wheel = |screen: &mut Screen, name: &str| {
        crate::reader::node(&mut screen.robot, name).state_description
    };
    assert_eq!(wheel(&mut screen, "Month").as_deref(), Some("October"));
    assert_eq!(wheel(&mut screen, "Year").as_deref(), Some("2026"));
    let labels = |screen: &mut Screen| -> Vec<String> {
        crate::reader::nodes(&mut screen.robot)
            .into_iter()
            .filter_map(|node| node.label)
            .collect()
    };
    let open = labels(&mut screen);
    for gone in ["Next month", "Thursday, October 1, 2026"] {
        assert!(!open.iter().any(|label| label == gone), "{open:?}");
    }
    // Up by two rows: December. The months turn on past it, the year stays.
    for (start_ms, month) in [(0, 12), (2000, 2)] {
        let bounds = crate::reader::node(&mut screen.robot, "Month").target_bounds();
        let x = bounds.x + bounds.width / 2.0;
        let middle = bounds.y + bounds.height / 2.0;
        let shell = screen.robot.shell_mut();
        shell.set_cursor_at_time(x, middle, Some(start_ms));
        shell.pointer_pressed_at_time(Some(start_ms));
        for step in 1..=10_i64 {
            shell.set_cursor_at_time(x, middle - step as f32 * 7.0, Some(start_ms + step * 30));
            shell.update();
        }
        shell.pointer_released_at_time(Some(start_ms + 800));
        screen.robot.wait_for_motion();
        assert_eq!(screen.state().displayed_month(), (2026, month));
    }
    assert_eq!(
        wheel(&mut screen, "Month").as_deref(),
        Some("February"),
        "a reader hears the month in the middle"
    );
    screen.tap("February 2026");
    screen.robot.wait_for_motion();
    let closed = labels(&mut screen);
    assert!(
        closed
            .iter()
            .any(|label| label == "Friday, February 27, 2026"),
        "{closed:?}"
    );
}

#[cfg(feature = "localization-formatting")]
#[test]
fn a_german_calendar_reads_in_german_and_starts_on_germany_s_first_day() {
    use cranpose_ui::{Catalog, Locale, ProvideLocalization};
    let catalog = Catalog::from_resources("en", &[]).expect("catalog");
    let mut robot = create_headless_robot_test(360, 480, move || {
        ProvideLocalization(&catalog, Locale::parse("de").expect("locale"), || {
            LiquidTheme(LiquidThemeSpec::default(), || {
                let picker = rememberLiquidDatePickerState(None, TODAY);
                CompositionLocalProvider([local_first_day_of_week().provides(None)], move || {
                    LiquidDatePicker(picker, TODAY, Modifier::empty().fill_max_width());
                });
            });
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    assert!(robot.find_by_text("Oktober 2026").exists());
    let tree = placed_semantics_from_shell(robot.shell_mut()).expect("semantics");
    let labels: Vec<String> = tree
        .flatten()
        .into_iter()
        .filter_map(|node| node.label.clone())
        .collect();
    for expected in ["Nächster Monat", "Dienstag, 20. Oktober 2026"] {
        assert!(labels.iter().any(|label| label == expected), "{labels:?}");
    }
    assert_eq!(
        column_names(&mut robot, ["MO", "DI", "MI", "DO", "FR", "SA", "SO"]),
        ["MO", "DI", "MI", "DO", "FR", "SA", "SO"]
    );
}
