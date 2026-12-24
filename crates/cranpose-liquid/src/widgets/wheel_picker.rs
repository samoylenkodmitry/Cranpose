use std::{cell::Cell, rc::Rc};

use cranpose_core::{SideEffect, derivedStateOf, remember};
use cranpose_macros::composable;
use cranpose_ui::{
    Alignment, Modifier, rememberLazyListStateWithPosition,
    widgets::{Box, BoxSpec},
};

use super::wheel::{PICKER_HEIGHT, Wheel, WheelAlign, WheelRows, WheelStyle, draw_band};
use crate::theme::liquid_colors;

/// A wheel of `options` that rests with `selected` in the band at its
/// middle. A drag or a fling turns it; once it comes to rest on another
/// option, `on_selected_change` receives that option's index. A new
/// `selected` from the caller turns the wheel to it. Readers hear `label`
/// with the option at the band and can step it like a slider. Size its
/// width with `modifier`; its height is the iOS wheel's 216 points.
///
/// UIKit's `UIPickerView` and SwiftUI's `Picker` with `.wheel`.
#[composable]
pub fn LiquidWheelPicker(
    modifier: Modifier,
    label: &str,
    options: &[&str],
    selected: usize,
    on_selected_change: impl Fn(usize) + 'static,
) {
    let options = WheelRows::once(options.iter().map(|option| (*option).to_owned()).collect());
    let on_selected_change: Rc<dyn Fn(usize)> = Rc::new(on_selected_change);
    let band = liquid_colors().quaternary_fill;
    let label = label.to_owned();
    Box(
        modifier
            .height(PICKER_HEIGHT)
            .draw_behind(move |scope| draw_band(scope, WheelStyle::Picker, band)),
        BoxSpec::default().content_alignment(Alignment::CENTER),
        move || {
            let on_selected_change = Rc::clone(&on_selected_change);
            SelectionWheel(
                Modifier::empty().fill_max_width(),
                label.clone(),
                options.clone(),
                selected,
                move |index| on_selected_change(index),
                WheelStyle::Picker,
                WheelAlign::Center,
            );
        },
    );
}

// A wheel that turns to `selected` and tells `on_selected_change` the option on
// which a finger leaves it.
#[composable]
pub(super) fn SelectionWheel(
    modifier: Modifier,
    label: String,
    options: WheelRows,
    selected: usize,
    on_selected_change: impl Fn(usize) + 'static,
    style: WheelStyle,
    align: WheelAlign,
) {
    let first = options.row(selected);
    let selected = options.value(first);
    let list = rememberLazyListStateWithPosition(first, 0.0);
    // The caller's last selection, to tell its changes from the wheel's.
    let known = remember(|| Rc::new(Cell::new(selected))).with(Rc::clone);
    let resting = {
        let options = options.clone();
        derivedStateOf(move || {
            (!list.is_scroll_in_progress()).then(|| options.value(options.middle(list, style)))
        })
        .get()
    };
    let rows = options.clone();
    SideEffect(move || {
        if known.replace(selected) != selected {
            let row = rows.row_beside(rows.middle(list, style), selected);
            list.scroll_to_item(row, 0.0);
        } else if let Some(value) = resting.filter(|value| *value != selected) {
            on_selected_change(value);
        }
    });
    Wheel(modifier, list, options, Some(label), style, align);
}
