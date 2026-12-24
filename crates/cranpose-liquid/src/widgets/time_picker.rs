//! A time picker of wheels, as the iOS time picker; it picks what Compose's
//! `TimePicker` picks.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{SideEffect, derivedStateOf, remember};
use cranpose_macros::composable;
use cranpose_ui::{
    AnimateScroll, LazyListState, Modifier, UiString, VerticalAlignment,
    rememberLazyListStateWithPosition,
    widgets::{Row, RowSpec},
};
use cranpose_ui_layout::{HorizontalAlignment, LinearArrangement};

use super::wheel::{
    PICKER_HEIGHT, Wheel, WheelAlign, WheelRows, WheelStyle, WheelTurns, draw_band,
};
use crate::theme::liquid_colors;

// The iOS 27 time picker, read off the native accessibility frames and
// captures at 3x: wheels 5 points apart, centered as a group. The hour wheel
// is 59 points wide on a 24-hour clock and 55 on a 12-hour one, the minute
// wheel 50 and the day-half wheel 65. Minutes and day halves sit centered in
// their wheels. Hours end 26 points from the left of their wheel above and
// below the lens and 28.6 points from it inside the lens.
const STYLE: WheelStyle = WheelStyle::Time;
const GAP: f32 = 5.0;
const HOUR_WIDTH_24: f32 = 59.0;
const HOUR_WIDTH_12: f32 = 55.0;
const MINUTE_WIDTH: f32 = 50.0;
const PERIOD_WIDTH: f32 = 65.0;
const HOURS: WheelAlign = WheelAlign::End {
    outer: 26.0,
    lens: 28.6,
};

const HOURS_24: WheelTurns = WheelTurns::endless(24);
const HOURS_12: WheelTurns = WheelTurns::endless(12);
const MINUTES: WheelTurns = WheelTurns::endless(60);
const PERIODS: WheelTurns = WheelTurns::once(2);

/// The time a [`LiquidTimePicker`] shows.
#[derive(Clone, Copy, PartialEq)]
pub struct LiquidTimePickerState {
    hours: LazyListState,
    minutes: LazyListState,
    periods: LazyListState,
    twelve_hour: bool,
}

impl LiquidTimePickerState {
    fn hour_turns(self) -> WheelTurns {
        if self.twelve_hour { HOURS_12 } else { HOURS_24 }
    }

    /// The hour, 0 through 23.
    pub fn hour(&self) -> u8 {
        let hour = self.hour_turns().value(self.hours, STYLE);
        if self.twelve_hour {
            (hour + 12 * PERIODS.value(self.periods, STYLE)) as u8
        } else {
            hour as u8
        }
    }

    /// The minute, 0 through 59.
    pub fn minute(&self) -> u8 {
        MINUTES.value(self.minutes, STYLE) as u8
    }

    /// Turns the wheels to `hour` (0 through 23) and `minute`.
    pub fn set_time(&self, hour: u8, minute: u8) {
        let hour = usize::from(hour.min(23));
        if self.twelve_hour {
            PERIODS.turn_to(self.periods, STYLE, hour / 12);
        }
        let turns = self.hour_turns();
        turns.turn_to(self.hours, STYLE, hour % turns.values());
        MINUTES.turn_to(self.minutes, STYLE, usize::from(minute.min(59)));
    }

    /// Whether the hours run through 24 rather than twice through 12.
    pub fn is_24_hour(&self) -> bool {
        !self.twelve_hour
    }
}

// Whether the app's locale counts hours through 24.
fn locale_uses_24_hours() -> bool {
    #[cfg(feature = "localization-formatting")]
    if let Ok(formatters) = cranpose_ui::localization::local_formatters() {
        return formatters.uses_24_hour_clock();
    }
    false
}

// The names of the two halves of a 12-hour day.
fn day_periods() -> [String; 2] {
    #[cfg(feature = "localization-formatting")]
    if let Ok(periods) = cranpose_ui::localization::local_formatters()
        .and_then(|formatters| formatters.day_periods())
    {
        return periods;
    }
    ["AM".to_owned(), "PM".to_owned()]
}

/// Remembers a time picker's state at `hour` (0 through 23) and `minute`.
/// `is_24_hour` picks the clock; `None` takes the clock of the app's
/// language with the `localization-formatting` feature, else 12 hours.
#[composable]
pub fn rememberLiquidTimePickerState(
    hour: u8,
    minute: u8,
    is_24_hour: Option<bool>,
) -> LiquidTimePickerState {
    let twelve_hour = !is_24_hour.unwrap_or_else(locale_uses_24_hours);
    let hour = usize::from(hour.min(23));
    let turns = if twelve_hour { HOURS_12 } else { HOURS_24 };
    LiquidTimePickerState {
        hours: rememberLazyListStateWithPosition(turns.row(hour % turns.values()), 0.0),
        minutes: rememberLazyListStateWithPosition(MINUTES.row(usize::from(minute.min(59))), 0.0),
        periods: rememberLazyListStateWithPosition(PERIODS.row(hour / 12), 0.0),
        twelve_hour,
    }
}

/// A time of day on wheels: hours, minutes and, on a 12-hour clock, the
/// half of the day. A wheel turns by a drag or a fling and rests on whole
/// rows; a reader hears each wheel as its name and value and adjusts it.
#[composable]
pub fn LiquidTimePicker(state: LiquidTimePickerState, modifier: Modifier) {
    let hours = WheelRows {
        labels: if state.twelve_hour {
            (0..12)
                .map(|hour| if hour == 0 { 12 } else { hour }.to_string())
                .collect()
        } else {
            (0..24).map(|hour: u8| format!("{hour:02}")).collect()
        },
        turns: state.hour_turns(),
    };
    let minutes = WheelRows {
        labels: (0..60).map(|minute: u8| format!("{minute:02}")).collect(),
        turns: MINUTES,
    };
    let periods = WheelRows {
        labels: day_periods().into_iter().collect(),
        turns: PERIODS,
    };
    if state.twelve_hour {
        TurnDayHalf(state.hours, state.periods);
    }
    let (hour_name, minute_name) = (UiString::Hour.resolve(), UiString::Minute.resolve());
    let band = liquid_colors().quaternary_fill;
    let hour_width = if state.twelve_hour {
        HOUR_WIDTH_12
    } else {
        HOUR_WIDTH_24
    };
    Row(
        modifier
            .height(PICKER_HEIGHT)
            .draw_behind(move |scope| draw_band(scope, STYLE, band)),
        RowSpec::default()
            .vertical_alignment(VerticalAlignment::CenterVertically)
            .horizontal_arrangement(LinearArrangement::spaced_by_aligned(
                GAP,
                HorizontalAlignment::CenterHorizontally,
            )),
        move || {
            Wheel(
                Modifier::empty().width(hour_width),
                state.hours,
                hours.clone(),
                Some(hour_name.clone()),
                STYLE,
                HOURS,
            );
            Wheel(
                Modifier::empty().width(MINUTE_WIDTH),
                state.minutes,
                minutes.clone(),
                Some(minute_name.clone()),
                STYLE,
                WheelAlign::Center,
            );
            if state.twelve_hour {
                Wheel(
                    Modifier::empty().width(PERIOD_WIDTH),
                    state.periods,
                    periods.clone(),
                    None,
                    STYLE,
                    WheelAlign::Center,
                );
            }
        },
    );
}

// Turns the wheel of the day's halves when the hours pass 12, as native does
// while the finger still holds them.
#[composable]
fn TurnDayHalf(hours: LazyListState, periods: LazyListState) {
    let turn = derivedStateOf(move || HOURS_12.turn(hours, STYLE)).get();
    // The turn of the hours and the half to which the wheel last went.
    let last = remember(|| Rc::new(Cell::new((turn, None::<usize>)))).with(Rc::clone);
    SideEffect(move || {
        let (known, goal) = last.get();
        if (turn + known).is_multiple_of(2) {
            last.set((turn, goal));
            return;
        }
        let half = goal
            .filter(|_| periods.is_scroll_in_progress())
            .unwrap_or_else(|| PERIODS.value(periods, STYLE));
        last.set((turn, Some(1 - half)));
        periods.animate_scroll_to_item(1 - half, 0.0);
    });
}
