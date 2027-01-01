// Every item of a list that leaves the screen ends its effect, and one that
// comes back starts it again.

use crate::{
    robot_exit, robot_launch,
    robot_page::{drag_by, item_counts, pass, text_bounds, ItemCounts},
};

use cranpose::{LazyItems, Robot};
use cranpose_core::{DisposableEffect, DisposableEffectResult, MutableState};
use cranpose_foundation::lazy::{rememberLazyListState, LazyListScope, LazyListState};
use cranpose_macros::composable;
use cranpose_ui::{
    PaddingValues,
    widgets::*, Color, ColumnSpec, LinearArrangement, Modifier, RowSpec, TextStyle,
    VerticalAlignment,
};

const ITEMS: usize = 20;
// The items that the list may keep beside the ones on the screen.
const SPARE_ITEMS: usize = 4;
const LIST_MIDDLE: (f32, f32) = (400.0, 330.0);

#[derive(Clone, Default, PartialEq)]
struct LifecycleStats {
    total_composes: usize,
    total_effects: usize,
    total_disposes: usize,
}

#[composable]
fn stats_display(stats: MutableState<LifecycleStats>) {
    let current = stats.get();
    Text(
        format!(
            "Stats: C={} E={} D={}",
            current.total_composes, current.total_effects, current.total_disposes
        ),
        Modifier::empty()
            .padding(8.0)
            .background(Color(0.0, 0.4, 0.2, 0.8))
            .rounded_corners(8.0),
        TextStyle::default(),
    );
}

fn lifecycle_lazy_list(state: LazyListState, stats: MutableState<LifecycleStats>) {
    LazyColumn(
        Modifier::empty()
            .fill_max_width()
            .height(400.0)
            .background(Color(0.05, 0.05, 0.1, 1.0))
            .rounded_corners(12.0),
        state,
        LazyColumnSpec::new()
            .vertical_arrangement(LinearArrangement::SpacedBy(4.0))
            .content_padding(PaddingValues::symmetric(0.0, 8.0)),
        |scope| {
            scope.items(LazyItems::new(ITEMS).key(|i: usize| i as u64), move |index| {
                lifecycle_item(index, stats);
            });
        },
    );
}

#[composable]
fn lifecycle_test_app() {
    let stats: MutableState<LifecycleStats> =
        cranpose_core::remember(|| cranpose_core::mutableStateOf(LifecycleStats::default()))
            .with(|state| *state);
    let state = rememberLazyListState();

    Column(
        Modifier::empty()
            .fill_max_size()
            .padding(16.0)
            .background(Color(0.08, 0.08, 0.12, 1.0)),
        ColumnSpec::new().vertical_arrangement(LinearArrangement::SpacedBy(8.0)),
        move || {
            Text(
                "LazyList Lifecycle Test",
                Modifier::empty()
                    .padding(12.0)
                    .background(Color(0.2, 0.3, 0.5, 0.8))
                    .rounded_corners(8.0),
                TextStyle::default(),
            );

            stats_display(stats);

            Text(
                format!("{ITEMS} items - scroll to test lifecycle"),
                Modifier::empty().padding(8.0),
                TextStyle::default(),
            );

            lifecycle_lazy_list(state, stats);
        },
    );
}

#[composable]
fn lifecycle_item(index: usize, stats: MutableState<LifecycleStats>) {
    println!("  [COMPOSE] Item {index} composition");
    let item_cranpose_count: MutableState<usize> = cranpose_core::remember(|| {
        stats.update(|s| s.total_composes += 1);
        println!("  [COMPOSE] Item {index} first composition");
        cranpose_core::mutableStateOf(1usize)
    })
    .with(|s| *s);

    DisposableEffect(index, move |_key| {
        stats.update(|s| s.total_effects += 1);
        println!("  [EFFECT] Item {index} effect started");

        DisposableEffectResult::new(move || {
            stats.update(|s| s.total_disposes += 1);
            println!("  [DISPOSE] Item {index} disposed");
        })
    });

    Row(
        Modifier::empty()
            .fill_max_width()
            .padding(8.0)
            .background(if index.is_multiple_of(2) {
                Color(0.12, 0.16, 0.28, 0.9)
            } else {
                Color(0.18, 0.12, 0.28, 0.9)
            })
            .rounded_corners(8.0),
        RowSpec::new()
            .horizontal_arrangement(LinearArrangement::SpacedBy(12.0))
            .vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            Text(
                format!("Item #{index}"),
                Modifier::empty().padding(4.0),
                TextStyle::default(),
            );
            Text(
                format!("C:{}", item_cranpose_count.get()),
                Modifier::empty()
                    .padding(4.0)
                    .background(Color(0.0, 0.3, 0.0, 0.5))
                    .rounded_corners(4.0),
                TextStyle::default(),
            );
        },
    );
}

// The counts of the list, whose live items must be the ones on the screen.
fn counts_of_shown_items(robot: &Robot, step: &str) -> ItemCounts {
    let _ = robot.wait_for_idle();
    let shown: Vec<usize> = (0..ITEMS)
        .filter(|item| text_bounds(robot, &format!("Item #{item}")).is_some())
        .collect();
    println!("{step}: the list shows the items {shown:?}");
    let counts = item_counts(robot, "Stats:");
    let alive = counts.alive();
    if !(shown.len()..=shown.len() + SPARE_ITEMS).contains(&alive) {
        let shown = shown.len();
        robot_exit::fail(robot, &format!("{step}: {alive} items are alive and {shown} show"));
    }
    counts
}

pub(crate) fn main() {
    env_logger::init();
    println!("=== LazyList Lifecycle Robot Test ===");

    robot_launch::launch("Lifecycle Test", 800, 600)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(50);
            let start = counts_of_shown_items(&robot, "start");
            if start.composes != start.effects || start.disposes != 0 {
                robot_exit::fail(&robot, "an item of the first screen has no effect of its own");
            }
            drag_by(&robot, LIST_MIDDLE, -200.0);
            let down = counts_of_shown_items(&robot, "after a scroll down");
            if down.disposes == 0 {
                robot_exit::fail(&robot, "no item that left the screen ended its effect");
            }
            drag_by(&robot, LIST_MIDDLE, 200.0);
            let back = counts_of_shown_items(&robot, "after the way back");
            if back.effects == down.effects {
                robot_exit::fail(&robot, "no item that came back started its effect");
            }
            pass(&robot, "the effects of the items follow the screen");
        })
        .run(lifecycle_test_app);
}
