// The twins of the native lists: a table's rows, a list that refreshes and a
// row with swipe actions.

use cranpose::{
    composable,
    liquid::prelude::*,
    local_safe_area_insets,
    widgets::{Box, BoxSpec, Column, ColumnSpec, Text},
    Brush, Color, HorizontalAlignment, Modifier,
};

use super::body;

// The native fixture's list of 20 rows below the status bar, as UIKit insets a
// table. It refreshes from the start or from the first pull on.
#[composable]
pub(super) fn ReferenceRefresh(from_the_start: bool) {
    let refreshing = cranpose::rememberMutableStateOf(move || from_the_start);
    let scroll = cranpose::rememberScrollState!(0.0);
    let top = local_safe_area_insets().current().top;
    LiquidPullToRefreshBox(
        Modifier::empty()
            .fill_max_size()
            .padding_each(0.0, top, 0.0, 0.0),
        refreshing.get(),
        "Refresh",
        move || refreshing.set(true),
        move || ReferenceRows(scroll),
    );
}

#[composable]
fn ReferenceRows(scroll: cranpose::ScrollState) {
    Column(
        Modifier::empty()
            .fill_max_size()
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        || {
            for row in 1..=20 {
                LiquidListRow(
                    Modifier::empty().fill_max_width(),
                    LiquidListRowSpec::default().with_separator(true),
                    || {},
                    move || {
                        Text(format!("Row {row}"), Modifier::empty(), body());
                    },
                );
            }
        },
    );
}

// Three list rows as the native tables show them: 300 points wide in an even
// variant and as wide as the screen in an odd one, plain in 0 and 1 and in a
// section on the grouped background in 2 and 3. Variant 4 shows one plain row
// of each width, for the margins that go with it.
#[composable]
pub(super) fn ReferenceListRow(variant: usize) {
    if variant == 4 {
        let centred =
            ColumnSpec::default().horizontal_alignment(HorizontalAlignment::CenterHorizontally);
        Column(Modifier::empty(), centred, || {
            for width in [
                320.0, 340.0, 350.0, 360.0, 370.0, 375.0, 380.0, 385.0, 390.0, 395.0, 402.0,
            ] {
                Box(
                    Modifier::empty().size_points(width, 54.0),
                    BoxSpec::default(),
                    || ReferenceContentRow(true),
                );
            }
        });
        return;
    }
    let grouped = variant >= 2;
    let wide = !variant.is_multiple_of(2);
    let table = if wide {
        Modifier::empty().fill_max_width()
    } else {
        Modifier::empty().width(300.0)
    };
    let table = table.height(240.0);
    if !grouped {
        Column(table, ColumnSpec::default(), || {
            for _ in 0..3 {
                ReferenceContentRow(true);
            }
        });
        return;
    }
    let background = if liquid_colors().is_dark {
        Color::BLACK
    } else {
        Color::from_rgb_u8(242, 242, 247)
    };
    let inset = if wide { 16.0 } else { 0.0 };
    Box(
        table.draw_behind(move |scope| scope.draw_rect(Brush::solid(background))),
        BoxSpec::default(),
        move || {
            LiquidListSection(
                Modifier::empty().padding_each(inset, 35.0, inset, 0.0),
                "",
                || {
                    for row in 0..3 {
                        ReferenceContentRow(row < 2);
                    }
                },
            );
        },
    );
}

#[composable]
fn ReferenceContentRow(separator: bool) {
    LiquidListRow(
        Modifier::empty(),
        LiquidListRowSpec::default().with_separator(separator),
        || {},
        || {
            Text("Content", Modifier::empty(), body());
        },
    );
}

// A list row with Flag and a destructive Delete at its trailing edge and Pin
// at its leading edge, as the native fixture shows them. The fixture lets a swipe
// across the row run Delete under the value 1 alone.
#[composable]
pub(super) fn ReferenceSwipeActions(full_swipe: bool) {
    let colors = liquid_colors();
    LiquidSwipeActions(
        Modifier::empty().width(300.0).height(44.0),
        move |scope| {
            scope.allows_full_swipe(full_swipe);
            scope.trailing("Delete", colors.destructive, || {});
            scope.trailing("Flag", colors.warning, || {});
            scope.leading("Pin", colors.accent, || {});
        },
        || {
            LiquidListRow(
                Modifier::empty().width(300.0),
                LiquidListRowSpec::default().with_separator(true),
                || {},
                || {
                    Text("Content", Modifier::empty(), body());
                },
            );
        },
    );
}
