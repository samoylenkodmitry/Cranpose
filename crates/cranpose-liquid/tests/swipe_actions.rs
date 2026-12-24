// `LiquidSwipeActions` through the headless robot: a swipe toward the
// leading edge shows the trailing actions, the first at the edge, all as wide
// as the widest; a tap on one runs it and closes the row; a tap on the open
// row's content closes it; readers find every action among the row's custom
// actions. A swipe across the row runs the first action. A right-to-left row
// mirrors all of it.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_liquid::prelude::*;
use cranpose_testing::robot_assertions::{assert_approx_eq, find_semantics_node};
use cranpose_ui::{
    Alignment, LayoutDirection, Modifier, Point, ProvideLayoutDirection, SemanticsNode,
    execute_draw_commands,
    widgets::{Box, BoxSpec, Text},
};
use cranpose_ui_graphics::DrawPrimitive;

use crate::reader::{
    Log, Robot, boxes, custom_action, hold, layers_over, liquid_screen, node, nodes, slide,
    tap_node,
};

const ROW_Y: f32 = 122.0;

// A 300 by 44 row at (50, 100) in a 400 by 800 window, with Delete and Flag
// at its trailing edge and Pin at its leading edge.
fn row() -> (Robot, Log) {
    row_with(|_| {})
}

// The row after `options` ran on its scope.
fn row_with(options: fn(&LiquidSwipeActionsScope)) -> (Robot, Log) {
    let (robot, log, _) = row_of(LayoutDirection::Ltr, options);
    (robot, log)
}

// The row laid out in `initial`, with the state that holds its direction.
fn row_in(initial: LayoutDirection) -> (Robot, Log, MutableState<LayoutDirection>) {
    row_of(initial, |_| {})
}

fn row_of(
    initial: LayoutDirection,
    options: fn(&LiquidSwipeActionsScope),
) -> (Robot, Log, MutableState<LayoutDirection>) {
    let slot = Rc::new(Cell::new(None));
    let direction_slot = Rc::clone(&slot);
    let (robot, log) = liquid_screen(move |log| {
        let record = Rc::clone(log);
        let direction = remember(|| mutableStateOf(initial)).with(|state| *state);
        direction_slot.set(Some(direction));
        ProvideLayoutDirection(direction.get(), || {
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .padding_each(50.0, 100.0, 50.0, 0.0),
                BoxSpec::default().content_alignment(Alignment::TOP_START),
                move || {
                    let colors = liquid_colors();
                    let (delete, flag, pin) =
                        (Rc::clone(&record), Rc::clone(&record), Rc::clone(&record));
                    LiquidSwipeActions(
                        Modifier::empty().width(300.0).height(44.0),
                        move |scope| {
                            options(scope);
                            let (delete, flag, pin) =
                                (Rc::clone(&delete), Rc::clone(&flag), Rc::clone(&pin));
                            scope.trailing("Delete", colors.destructive, move || {
                                delete.borrow_mut().push("delete");
                            });
                            scope.trailing("Flag", colors.warning, move || {
                                flag.borrow_mut().push("flag");
                            });
                            scope.leading("Pin", colors.accent, move || {
                                pin.borrow_mut().push("pin");
                            });
                        },
                        || {
                            Text(
                                "Content",
                                Modifier::empty().padding(12.0),
                                liquid_typography().body,
                            );
                        },
                    );
                },
            );
        });
    });
    let direction = slot.get().expect("the row composed");
    (robot, log, direction)
}

fn shown(robot: &mut Robot, label: &str) -> bool {
    nodes(robot).iter().any(|node| {
        node.label.as_deref() == Some(label)
            // The pill takes taps, so its bounds follow the drag.
            && node.touch_bounds.is_some_and(|bounds| bounds.x + bounds.width > 50.5 && bounds.x < 349.5)
    })
}

#[test]
fn a_swipe_shows_the_trailing_actions_with_the_first_at_the_edge() {
    let (mut robot, _) = row();
    assert!(
        !shown(&mut robot, "Delete"),
        "a closed row hides its actions"
    );
    swipe(&mut robot, 320.0, 120.0);
    let delete = node(&mut robot, "Delete").target_bounds();
    let flag = node(&mut robot, "Flag").target_bounds();
    assert_approx_eq(
        delete.x + delete.width,
        340.0,
        0.01,
        "Delete ends 10 from the edge",
    );
    assert_approx_eq(
        delete.x - flag.x - flag.width,
        10.0,
        0.01,
        "the pills sit 10 apart",
    );
    assert_approx_eq(
        flag.width,
        delete.width,
        0.01,
        "the pills share the widest label's width",
    );
    // The 4.5 point insets round to whole pixels at this density.
    let heights = pill_heights(&mut robot);
    assert_eq!(heights.len(), 2);
    for height in heights {
        assert_approx_eq(height, 35.0, 1.0, "a pill is 9 points shorter than the row");
    }
    assert!(!shown(&mut robot, "Pin"), "the leading action stays hidden");
}

// How tall each pill is drawn.
fn pill_heights(robot: &mut Robot) -> Vec<f32> {
    boxes(robot, |node| {
        let commands = node.node_data.modifier_slices().draw_commands();
        execute_draw_commands(commands, node.rect.size())
            .into_iter()
            .filter_map(|primitive| match primitive {
                DrawPrimitive::RoundRect { rect, .. } => Some(rect.height),
                _ => None,
            })
            .collect()
    })
}

// Drags the row from `from` to `to` and waits until it stands still.
fn swipe(robot: &mut Robot, from: f32, to: f32) {
    robot.drag(from, ROW_Y, to, ROW_Y);
    robot.wait_for_motion();
}

// Puts a finger down on the closed row, moves it `left` points to the left and
// holds it until the row stands still.
fn hold_aside(robot: &mut Robot, left: f32) {
    hold(robot, 330.0, ROW_Y, 0);
    slide(
        robot,
        Point::new(330.0, ROW_Y),
        Point::new(330.0 - left, ROW_Y),
    );
    robot.wait_for_motion();
}

// Where the row's content starts, from where it rests.
fn content(robot: &mut Robot) -> f32 {
    let to_window = layers_over(robot, "Content")
        .expect("the content")
        .to_window;
    to_window.map_point(Point::ZERO).x - 50.0
}

#[test]
fn a_swipe_across_the_row_runs_its_first_action_and_closes_it() {
    let (mut robot, log) = row();
    hold_aside(&mut robot, 250.0);
    assert!(log.borrow().is_empty(), "nothing runs under the finger");
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["delete"]);
    assert_approx_eq(content(&mut robot), 0.0, 0.01, "the row closed");
    assert!(!shown(&mut robot, "Delete"), "the actions went away");

    swipe(&mut robot, 70.0, 340.0);
    assert_eq!(*log.borrow(), ["delete", "pin"], "the other way runs Pin");
}

#[test]
fn a_finger_that_comes_back_leaves_the_row_open() {
    let (mut robot, log) = row();
    hold_aside(&mut robot, 250.0);
    slide(
        &mut robot,
        Point::new(80.0, ROW_Y),
        Point::new(190.0, ROW_Y),
    );
    robot.wait_for_motion();
    robot.mouse_up();
    robot.wait_for_motion();
    assert!(log.borrow().is_empty(), "no action ran");
    let delete = node(&mut robot, "Delete").target_bounds();
    assert_approx_eq(delete.x + delete.width, 340.0, 0.01, "the row rests open");
}

#[test]
fn the_first_action_pushes_the_others_with_the_content() {
    let (mut robot, _) = row();
    swipe(&mut robot, 320.0, 120.0);
    let open = content(&mut robot);
    let flag = node(&mut robot, "Flag").target_bounds().x;
    let mut robot = row().0;
    hold_aside(&mut robot, 200.0);
    let past = content(&mut robot) - open;
    assert!(
        past < -5.0,
        "the finger holds the row past its pills: {past}"
    );
    assert_approx_eq(
        node(&mut robot, "Flag").target_bounds().x - flag,
        past,
        0.6,
        "Flag stays beside the content",
    );
}

#[test]
fn the_content_goes_ahead_of_the_finger_when_the_first_action_arms() {
    let (mut robot, _) = row();
    hold_aside(&mut robot, 205.0);
    let before = content(&mut robot);
    slide(
        &mut robot,
        Point::new(125.0, ROW_Y),
        Point::new(80.0, ROW_Y),
    );
    robot.wait_for_motion();
    let moved = before - content(&mut robot);
    assert!(
        moved > 55.0 && moved < 85.0,
        "the content went {moved} points for 45 of the finger"
    );
}

#[test]
fn a_row_without_a_full_swipe_opens_and_resists() {
    let (mut robot, log) = row_with(|scope| scope.allows_full_swipe(false));
    hold_aside(&mut robot, 250.0);
    // The size of a pill follows the content on a spring.
    for _ in 0..30 {
        robot.advance_time(16_666_667);
    }
    let held = content(&mut robot);
    let stretched = layers_over(&mut robot, "Delete").expect("Delete shows");
    robot.mouse_up();
    robot.wait_for_motion();
    assert!(log.borrow().is_empty(), "no action ran");
    let open = content(&mut robot);
    let delete = node(&mut robot, "Delete").target_bounds();
    assert_approx_eq(delete.x + delete.width, 340.0, 0.01, "the row rests open");
    let past = open - held;
    assert!(
        past > 5.0 && past < 0.3 * 250.0,
        "the content went only {past} points past its pills"
    );
    // Native's pills are 1.107 times their size where the content is 1.152 times as
    // far aside as in the open row.
    let expected = 1.0 + 0.7 * past / -open;
    assert_approx_eq(stretched.scale, expected, 0.01, "the pills grow");
}

#[test]
fn a_right_to_left_row_shows_its_trailing_actions_on_the_left() {
    let (mut robot, _, _) = row_in(LayoutDirection::Rtl);
    swipe(&mut robot, 80.0, 280.0);
    let delete = node(&mut robot, "Delete").target_bounds();
    assert_approx_eq(delete.x, 60.0, 0.01, "Delete starts 10 from the left edge");
    assert!(!shown(&mut robot, "Pin"), "the leading action stays hidden");
}

#[test]
fn a_row_follows_a_direction_changed_on_screen() {
    let (mut robot, _, direction) = row_in(LayoutDirection::Ltr);
    direction.set(LayoutDirection::Rtl);
    robot.wait_for_idle();
    swipe(&mut robot, 80.0, 280.0);
    let delete = node(&mut robot, "Delete").target_bounds();
    assert_approx_eq(delete.x, 60.0, 0.01, "the drag follows the new direction");
}

#[test]
fn a_tap_on_an_action_runs_it_and_closes_the_row() {
    let (mut robot, log) = row();
    swipe(&mut robot, 320.0, 120.0);
    tap_node(&mut robot, "Flag");
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["flag"]);
    assert!(!shown(&mut robot, "Flag"), "the row closed");

    swipe(&mut robot, 80.0, 280.0);
    assert!(shown(&mut robot, "Pin"), "a swipe the other way shows Pin");
    tap_node(&mut robot, "Pin");
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["flag", "pin"]);
}

#[test]
fn a_tap_on_the_open_content_closes_the_row() {
    let (mut robot, log) = row();
    swipe(&mut robot, 320.0, 120.0);
    assert!(shown(&mut robot, "Delete"));
    robot.click_at(70.0, ROW_Y);
    robot.wait_for_motion();
    assert!(!shown(&mut robot, "Delete"), "the row closed");
    assert!(log.borrow().is_empty(), "no action ran");
}

#[test]
fn readers_find_every_action_on_the_row() {
    let (mut robot, log) = row();
    let tree = robot.shell_mut().semantics_tree().expect("semantics");
    let labels = |node: &SemanticsNode| {
        node.details()
            .custom_actions
            .iter()
            .map(|action| action.label.clone())
            .collect::<Vec<_>>()
    };
    let row = find_semantics_node(tree.root(), &|node| !labels(node).is_empty())
        .expect("the row offers its actions");
    assert_eq!(labels(row), ["Delete", "Flag", "Pin"]);
    custom_action(&mut robot, "Flag").invoke();
    assert_eq!(*log.borrow(), ["flag"]);
}
