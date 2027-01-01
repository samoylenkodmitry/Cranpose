//! A month calendar to pick a day in, as Compose's `DatePicker`.

use std::rc::Rc;

use cranpose_animation::{animateFloatAsState, spring};
use cranpose_core::{MutableState, mutableStateOf, remember, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_ui::{
    Alignment, GraphicsLayer, HorizontalAlignment, Indication, LinearArrangement, Modifier, Point,
    SemanticsConfiguration, SemanticsExpand, SemanticsWidgetRole, Size, TextStyle, UiString,
    VerticalAlignment,
    text::{FontWeight, TextAlign},
    widgets::{
        AnimatedVisibility, Box, BoxSpec, Column, ColumnSpec, Crossfade, Row, RowSpec, Text,
        fade_in, fade_out,
    },
};
use cranpose_ui_graphics::{Brush, Color, DrawScope};

use super::{
    calendar_text::{CalendarText, rememberCalendarText},
    chevron::{Chevron, ChevronTip},
    wheel::{
        PICKER_HEIGHT, WheelAlign, WheelRows, WheelStyle, WheelTurns, draw_band, lens_label_width,
    },
    wheel_picker::SelectionWheel,
};
use crate::theme::{liquid_colors, liquid_typography};

/// A day of the Gregorian calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CalendarDate {
    /// The Gregorian year, for example 2026.
    pub year: i32,
    /// 1 for January through 12 for December.
    pub month: u8,
    /// 1 through the length of the month.
    pub day: u8,
}

// The Gregorian leap cycle repeats every 400 years. Counting from March
// places the leap day at the end of each year.
const DAYS_PER_ERA: i64 = 146_097;
const UNIX_EPOCH_OFFSET: i64 = 719_468;

impl CalendarDate {
    /// The date, or `None` when the month has no such day.
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        (1..=12).contains(&month).then_some(())?;
        (1..=days_in_month(year, month))
            .contains(&day)
            .then_some(Self { year, month, day })
    }

    /// The date `days` days after 1970-01-01. An app reads today from its
    /// clock in its time zone and passes it here.
    pub fn from_unix_days(days: i64) -> Self {
        // Howard Hinnant's civil_from_days.
        let shifted = days + UNIX_EPOCH_OFFSET;
        let era = shifted.div_euclid(DAYS_PER_ERA);
        let day_of_era = shifted.rem_euclid(DAYS_PER_ERA);
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_index = (5 * day_of_year + 2) / 153;
        let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u8;
        let month = if month_index < 10 {
            month_index + 3
        } else {
            month_index - 9
        } as u8;
        let year = (year_of_era + era * 400 + i64::from(month <= 2)) as i32;
        Self { year, month, day }
    }

    /// The signed number of days since 1970-01-01 for this Gregorian date.
    /// This is the inverse of [`Self::from_unix_days`] for a valid date.
    pub fn unix_days(self) -> i64 {
        // Howard Hinnant's days_from_civil.
        let year = i64::from(self.year) - i64::from(self.month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let month_index = (i64::from(self.month) - 3).rem_euclid(12);
        let day_of_year = (153 * month_index + 2) / 5 + i64::from(self.day) - 1;
        let day_of_era = 365 * year_of_era + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * DAYS_PER_ERA + day_of_era - UNIX_EPOCH_OFFSET
    }

    /// The day of the week, 1 for Monday through 7 for Sunday.
    pub fn weekday(self) -> u8 {
        // The Unix epoch was a Thursday.
        (self.unix_days() + 3).rem_euclid(7) as u8 + 1
    }
}

/// How many days `month` of `year` has.
pub fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        2 if year.rem_euclid(4) == 0
            && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0) =>
        {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The month before or after `(year, month)`, by `step` months.
fn shift_month((year, month): (i32, u8), step: i32) -> (i32, u8) {
    let index = year * 12 + i32::from(month) - 1 + step;
    (index.div_euclid(12), (index.rem_euclid(12) + 1) as u8)
}

/// Which day a [`LiquidDatePicker`] has picked and which month it shows.
#[derive(Clone, Copy, PartialEq)]
pub struct LiquidDatePickerState {
    selected: MutableState<Option<CalendarDate>>,
    month: MutableState<(i32, u8)>,
}

impl LiquidDatePickerState {
    /// The picked day.
    pub fn selected(&self) -> Option<CalendarDate> {
        self.selected.get()
    }

    /// Picks `date`, or nothing, and shows its month.
    pub fn select(&self, date: Option<CalendarDate>) {
        if let Some(date) = date {
            self.month.set((date.year, date.month));
        }
        self.selected.set(date);
    }

    /// The month the picker shows, as `(year, month)`.
    pub fn displayed_month(&self) -> (i32, u8) {
        self.month.get()
    }

    /// Shows `month` of `year`.
    pub fn show_month(&self, year: i32, month: u8) {
        self.month.set((year, month.clamp(1, 12)));
    }
}

/// Remembers a date picker's state with `selected` picked; it shows the
/// month of `selected`, else the month of `today`.
#[composable]
pub fn rememberLiquidDatePickerState(
    selected: Option<CalendarDate>,
    today: CalendarDate,
) -> LiquidDatePickerState {
    let shown = selected.unwrap_or(today);
    remember(move || LiquidDatePickerState {
        selected: mutableStateOf(selected),
        month: mutableStateOf((shown.year, shown.month)),
    })
    .with(|state| *state)
}

// The iOS 27 graphical date picker, measured on the simulator at 3x: a header
// 44 points tall with the month 20 points in, the weekdays under it in 13 point
// capitals and weeks 133/3 points apart in 20 point digits. The columns share
// the width between margins of 29/3 points, 44 points each in a picker as wide
// as the narrowest iPhone allows. The picked day fills a circle 44 points wide.
const HEADER_HEIGHT: f32 = 44.0;
const TITLE_INSET: f32 = 20.0;
const TITLE_GAP: f32 = 20.0 / 3.0;
const TITLE_CHEVRON: Chevron = Chevron {
    width: 6.9,
    height: 11.94,
    stroke: 1.94,
    tip: ChevronTip::Right,
};
const MONTH_BUTTON_GAP: f32 = 5.0 / 3.0;
const MONTH_CHEVRON: Chevron = Chevron {
    width: 10.2,
    height: 17.5,
    stroke: 2.64,
    tip: ChevronTip::Right,
};
const GRID_MARGIN: f32 = 29.0 / 3.0;
const WEEKDAYS_HEIGHT: f32 = 29.0;
const WEEKDAYS_TOP: f32 = 11.6;
const CELL_HEIGHT: f32 = 133.0 / 3.0;
const DOT_RADIUS: f32 = 22.0;
// The wheels of the months and the years take the place of five weeks. The names
// of the months start at the left edge of their wheel, which is as wide as the
// longest of them and a space.
const WHEELS_HEIGHT: f32 = WEEKDAYS_HEIGHT + 5.0 * CELL_HEIGHT;
const WHEELS_MARGIN: f32 = 19.0 / 3.0;
const WHEELS_GAP: f32 = 5.0;
const MONTHS: WheelAlign = WheelAlign::Start {
    outer: 3.8,
    lens: 0.0,
};
const MONTH_WHEEL_SPACE: f32 = 20.5;
const YEAR_WIDTH: f32 = 75.0;
// The years that the wheel offers, those of Compose's `DatePicker`; it grows
// to hold the shown year.
const YEARS: std::ops::RangeInclusive<i32> = 1900..=2100;

/// A month calendar to pick a day in, as Compose's `DatePicker` and the
/// graphical style of SwiftUI's: the month and buttons to the months around it,
/// the weekdays from the first of the person's own week
/// ([`local_first_day_of_week`](cranpose_services::local_first_day_of_week)), and the days,
/// of which the picked one is filled and `today` in the accent. A tap, Space or
/// Enter picks a day; a tap on the month opens wheels of the months and years.
/// A reader hears each day as its full date and whether it is picked.
#[composable]
pub fn LiquidDatePicker(state: LiquidDatePickerState, today: CalendarDate, modifier: Modifier) {
    LiquidDatePickerWithDayContent(state, today, modifier, |_, _| {});
}

/// The month picker with a slot behind each day number for a marker or a preview.
/// The slot receives the date and whether it is selected. The picker keeps the
/// date label, keyboard focus and selection action. Content should be decorative.
#[composable]
pub fn LiquidDatePickerWithDayContent(
    state: LiquidDatePickerState,
    today: CalendarDate,
    modifier: Modifier,
    day_content: impl Fn(CalendarDate, bool) + Clone + 'static,
) {
    let text = rememberCalendarText();
    let choosing_month = rememberMutableStateOf(|| false);
    Column(modifier, ColumnSpec::default(), move || {
        Header(
            state,
            text.month_title(state.displayed_month()),
            choosing_month,
        );
        let text = text.clone();
        let day_content = day_content.clone();
        Crossfade(choosing_month.get(), spring(1.0, 300.0), move |choosing| {
            if choosing {
                MonthWheels(state, text.months());
            } else {
                MonthGrid(state, today, text.clone(), day_content.clone());
            }
        });
    });
}

// The month with the chevron that opens the wheels, and the buttons to the
// months around it.
#[composable]
fn Header(state: LiquidDatePickerState, title: String, choosing_month: MutableState<bool>) {
    let choosing = choosing_month.get();
    let colors = liquid_colors();
    let (accent, on_title) = (
        colors.accent,
        if choosing {
            colors.accent
        } else {
            colors.label
        },
    );
    let title_style = colored(liquid_typography().headline, on_title);
    let turn = animateFloatAsState(
        f32::from(choosing),
        spring(1.0, 300.0),
        "liquid-date-picker-chevron",
    );
    Row(
        Modifier::empty().fill_max_width().height(HEADER_HEIGHT),
        RowSpec::default().vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            let title = title.clone();
            let title_style = title_style.clone();
            Row(
                Modifier::empty()
                    .weight(1.0)
                    .fill_max_height()
                    .clickable_with_indication(Indication::NONE, move |_| {
                        choosing_month.set(!choosing);
                    })
                    .semantics(move |config: &mut SemanticsConfiguration| {
                        config.role = Some(SemanticsWidgetRole::Button);
                        let action = SemanticsExpand::new(move || {
                            choosing_month.set(!choosing);
                            true
                        });
                        if choosing {
                            config.collapse = Some(action);
                        } else {
                            config.expand = Some(action);
                        }
                    })
                    .padding_horizontal(TITLE_INSET),
                RowSpec::default()
                    .vertical_alignment(VerticalAlignment::CenterVertically)
                    .horizontal_arrangement(LinearArrangement::spaced_by(TITLE_GAP)),
                move || {
                    Text(title.clone(), Modifier::empty(), title_style.clone());
                    Box(
                        Modifier::empty()
                            .size(Size::new(TITLE_CHEVRON.width, TITLE_CHEVRON.height))
                            .graphics_layer(move || GraphicsLayer {
                                rotation_z: 90.0 * turn.value(),
                                ..Default::default()
                            })
                            .draw_behind(move |scope| draw_centered(scope, TITLE_CHEVRON, accent)),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
            AnimatedVisibility(!choosing, fade_in(), fade_out(), move || {
                Row(
                    Modifier::empty(),
                    RowSpec::default()
                        .horizontal_arrangement(LinearArrangement::spaced_by(MONTH_BUTTON_GAP)),
                    move || {
                        MonthButton(state, ChevronTip::Left);
                        MonthButton(state, ChevronTip::Right);
                    },
                );
            });
        },
    );
}

// The button to the month before the shown one or after it.
#[composable]
fn MonthButton(state: LiquidDatePickerState, tip: ChevronTip) {
    let accent = liquid_colors().accent;
    let (step, name) = match tip {
        ChevronTip::Left => (-1, UiString::PreviousMonth),
        ChevronTip::Right => (1, UiString::NextMonth),
    };
    let chevron = Chevron {
        tip,
        ..MONTH_CHEVRON
    };
    Box(
        Modifier::empty()
            .size(Size::new(44.0, HEADER_HEIGHT))
            .clickable_with_indication(Indication::NONE, move |_| {
                let (year, month) = shift_month(state.displayed_month(), step);
                state.show_month(year, month);
            })
            .content_description(name.resolve())
            .draw_behind(move |scope| draw_centered(scope, chevron, accent)),
        BoxSpec::default(),
        || {},
    );
}

fn draw_centered(scope: &mut dyn DrawScope, chevron: Chevron, color: Color) {
    let size = scope.size();
    let center = Point::new(size.width * 0.5, size.height * 0.5);
    chevron.draw(scope, center, color);
}

// The weekdays and the days of the shown month.
#[composable]
fn MonthGrid(
    state: LiquidDatePickerState,
    today: CalendarDate,
    text: CalendarText,
    day_content: impl Fn(CalendarDate, bool) + Clone + 'static,
) {
    let shown = state.displayed_month();
    let selected = state.selected();
    let day_in_month = |day| CalendarDate {
        year: shown.0,
        month: shown.1,
        day,
    };
    // Days before the first of the month, back to the week's first day.
    let lead = (day_in_month(1).weekday() + 7 - text.first_weekday) % 7;
    let length = days_in_month(shown.0, shown.1);
    let weeks = (u16::from(lead) + u16::from(length)).div_ceil(7);
    let weekdays = text.weekdays();
    let days: Rc<[(CalendarDate, String)]> = (1..=length)
        .map(|day| (day_in_month(day), text.long_date(day_in_month(day))))
        .collect();
    Column(
        Modifier::empty()
            .fill_max_width()
            .padding_horizontal(GRID_MARGIN),
        ColumnSpec::default(),
        move || {
            WeekdayNames(weekdays.clone());
            for week in 0..weeks {
                let days = Rc::clone(&days);
                let day_content = day_content.clone();
                Row(
                    Modifier::empty().fill_max_width(),
                    RowSpec::default(),
                    move || {
                        for column in 0..7_u16 {
                            let day = (week * 7 + column)
                                .checked_sub(u16::from(lead))
                                .and_then(|index| days.get(usize::from(index)));
                            match day {
                                Some((date, description)) => DayCell(
                                    *date,
                                    description.clone(),
                                    selected == Some(*date),
                                    *date == today,
                                    state,
                                    day_content.clone(),
                                ),
                                None => {
                                    Box(
                                        Modifier::empty().weight(1.0).height(CELL_HEIGHT),
                                        BoxSpec::default(),
                                        || {},
                                    );
                                }
                            }
                        }
                    },
                );
            }
        },
    );
}

#[composable]
fn WeekdayNames(names: Vec<String>) {
    let mut style = colored(
        liquid_typography().footnote,
        liquid_colors().secondary_label,
    );
    style.span_style.font_weight = Some(FontWeight::SEMI_BOLD);
    style.paragraph_style.text_align = TextAlign::Center;
    Row(
        Modifier::empty()
            .fill_max_width()
            .height(WEEKDAYS_HEIGHT)
            .padding_each(0.0, WEEKDAYS_TOP, 0.0, 0.0),
        RowSpec::default().vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            for name in &names {
                Text(
                    name.clone(),
                    Modifier::empty().weight(1.0).hide_from_accessibility(),
                    style.clone(),
                );
            }
        },
    );
}

// Wheels of the months and the years, which turn the shown month, with one band
// behind both.
#[composable]
fn MonthWheels(state: LiquidDatePickerState, months: Vec<String>) {
    let (year, month) = state.displayed_month();
    let first_year = year.min(*YEARS.start());
    let years: Rc<[String]> = (first_year..=year.max(*YEARS.end()))
        .map(|year| year.to_string())
        .collect();
    let months: Rc<[String]> = months.into();
    let (month_name, year_name) = (UiString::Month.resolve(), UiString::Year.resolve());
    let month_width = lens_label_width(&months, WheelStyle::Time) + MONTH_WHEEL_SPACE;
    let band = liquid_colors().quaternary_fill;
    Row(
        Modifier::empty()
            .fill_max_width()
            .padding_symmetric(WHEELS_MARGIN, (WHEELS_HEIGHT - PICKER_HEIGHT) * 0.5)
            .height(PICKER_HEIGHT)
            .draw_behind(move |scope| draw_band(scope, WheelStyle::Time, band)),
        RowSpec::default().horizontal_arrangement(LinearArrangement::spaced_by_aligned(
            WHEELS_GAP,
            HorizontalAlignment::CenterHorizontally,
        )),
        move || {
            SelectionWheel(
                Modifier::empty().width(month_width),
                month_name.clone(),
                WheelRows {
                    labels: Rc::clone(&months),
                    turns: WheelTurns::endless(months.len()),
                },
                usize::from(month - 1),
                move |index| {
                    if let Some(month) = (1..=12).nth(index) {
                        state.show_month(state.displayed_month().0, month);
                    }
                },
                WheelStyle::Time,
                MONTHS,
            );
            SelectionWheel(
                Modifier::empty().width(YEAR_WIDTH),
                year_name.clone(),
                WheelRows {
                    labels: Rc::clone(&years),
                    turns: WheelTurns::once(years.len()),
                },
                (first_year..year).count(),
                move |index| {
                    if let Some(year) = (first_year..).nth(index) {
                        state.show_month(year, state.displayed_month().1);
                    }
                },
                WheelStyle::Time,
                WheelAlign::Center,
            );
        },
    );
}

fn colored(mut style: TextStyle, color: Color) -> TextStyle {
    style.span_style.color = Some(color);
    style
}

#[composable]
fn DayCell(
    date: CalendarDate,
    description: String,
    selected: bool,
    today: bool,
    state: LiquidDatePickerState,
    day_content: impl Fn(CalendarDate, bool) + 'static,
) {
    let colors = liquid_colors();
    let (dot, digits, weight) = match (selected, today) {
        (true, true) => (Some(colors.accent), colors.on_accent, FontWeight::SEMI_BOLD),
        (true, false) => (Some(colors.label), colors.background, FontWeight::SEMI_BOLD),
        (false, true) => (None, colors.accent, FontWeight::NORMAL),
        (false, false) => (None, colors.label, FontWeight::NORMAL),
    };
    let mut style = colored(liquid_typography().title3, digits);
    style.span_style.font_weight = Some(weight);
    Box(
        Modifier::empty()
            .weight(1.0)
            .height(CELL_HEIGHT)
            .draw_behind(move |scope| {
                if let Some(dot) = dot {
                    let size = scope.size();
                    let center = Point::new(size.width * 0.5, size.height * 0.5);
                    let radius = DOT_RADIUS.min(size.width * 0.5);
                    scope.draw_circle(Brush::solid(dot), center, radius);
                }
            })
            .selectable(selected, None, move || state.select(Some(date)))
            .content_description(description),
        BoxSpec::default().content_alignment(Alignment::CENTER),
        move || {
            day_content(date, selected);
            Text(
                date.day.to_string(),
                Modifier::empty().hide_from_accessibility(),
                style.clone(),
            );
        },
    );
}
