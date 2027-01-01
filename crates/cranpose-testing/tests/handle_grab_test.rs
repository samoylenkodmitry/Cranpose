// A finger seldom lands on the middle of a selection handle. The handle keeps
// the distance at which the finger took it, so the press alone moves nothing
// and a drag moves the edge as far as the finger goes.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::PointerSource;
use cranpose_core::remember;
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    BasicTextField, Key, KeyEvent, Modifier, Modifiers, Text, TextFieldState, TextStyle,
    clipboard_session::clipboard_read_text,
    text_selection::{HANDLE_GRAB_SLOP, HANDLE_RADIUS},
    widgets::SelectionContainer,
};
use cranpose_ui_graphics::Point;

use crate::support_text_field::text_width;

const TEXT: &str = "alpha beta gamma";
const AT: Point = Point::new(40.0, 120.0);
// How far beside a handle's middle the finger lands.
const BESIDE: f32 = 16.0;

type Robot = RobotTestRule<TestRenderer>;

// The middle of the lower handle after a finger held "alpha".
fn hold_first_word(robot: &mut Robot) -> Point {
    robot.wait_for_idle();
    robot.shell_mut().set_pointer_source(PointerSource::Touch);
    robot.mouse_move(AT.x + 10.0, AT.y + 6.0);
    robot.mouse_down();
    for _ in 0..40 {
        robot.advance_time(16_000_000);
    }
    robot.mouse_up();
    robot.wait_for_motion();
    lower_handle(robot)
}

fn lower_handle(robot: &mut Robot) -> Point {
    let width = 2.0 * (HANDLE_RADIUS + HANDLE_GRAB_SLOP);
    let targets = robot.shell_mut().scene().hit_targets();
    let rects = targets.iter().rev().map(|target| target.rect);
    let rect = rects
        .filter(|rect| (rect.width - width).abs() < 1.0)
        .find(|rect| rect.y >= AT.y - 5.0)
        .expect("a lower handle shows");
    Point::new(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5)
}

// Presses at `from`, goes by `travel` and lifts.
fn drag(robot: &mut Robot, from: Point, travel: f32) {
    robot.mouse_move(from.x, from.y);
    robot.mouse_down();
    robot.advance_time(16_000_000);
    if travel != 0.0 {
        robot.mouse_move(from.x + travel, from.y);
        robot.advance_time(16_000_000);
    }
    robot.mouse_up();
    robot.wait_for_motion();
}

fn beside(handle: Point, by: f32) -> Point {
    Point::new(handle.x + by, handle.y)
}

fn copied(robot: &mut Robot) -> Option<String> {
    let copy = KeyEvent::key_down_with_modifiers(Key::C, "c", Modifiers::COMMAND);
    robot.shell_mut().on_key_event(&copy);
    robot.shell_mut().app_context().enter(clipboard_read_text)
}

// Takes the lower handle beside its middle on either side.
fn check_end_handle(robot: &mut Robot) {
    let handle = hold_first_word(robot);
    assert_eq!(copied(robot).as_deref(), Some("alpha"), "the held word");
    for by in [BESIDE, -BESIDE] {
        drag(robot, beside(handle, by), 0.0);
        assert_eq!(
            copied(robot).as_deref(),
            Some("alpha"),
            "a press {by} beside the handle moves it"
        );
    }
    let travel = text_width(robot.shell_mut(), " beta");
    drag(robot, beside(handle, BESIDE), travel);
    assert_eq!(
        copied(robot).as_deref(),
        Some("alpha beta"),
        "the handle follows the finger"
    );
}

#[test]
fn the_handle_of_a_field_keeps_its_distance_to_the_finger() {
    let mut robot = create_headless_robot_test(400, 260, || {
        let state = remember(|| TextFieldState::new(TEXT)).with(|state| *state);
        BasicTextField(
            state,
            Modifier::empty().offset(AT.x, AT.y).width(300.0),
            TextStyle::default(),
        );
    });
    check_end_handle(&mut robot);
}

#[test]
fn the_handle_of_a_container_keeps_its_distance_to_the_finger() {
    let mut robot = create_headless_robot_test(400, 260, || {
        SelectionContainer(Modifier::empty().offset(AT.x, AT.y), || {
            Text(TEXT, Modifier::empty(), TextStyle::default());
        });
    });
    check_end_handle(&mut robot);
}

#[test]
fn the_handle_of_a_caret_keeps_its_distance_to_the_finger() {
    let shared = Rc::new(Cell::new(None));
    let captured = Rc::clone(&shared);
    let mut robot = create_headless_robot_test(400, 260, move || {
        let state = remember(|| TextFieldState::new(TEXT)).with(|state| *state);
        captured.set(Some(state));
        BasicTextField(
            state,
            Modifier::empty().offset(AT.x, AT.y).width(300.0),
            TextStyle::default(),
        );
    });
    robot.wait_for_idle();
    let state: TextFieldState = shared.get().expect("the field is composed");
    let (before, step) = (
        text_width(robot.shell_mut(), "alp"),
        text_width(robot.shell_mut(), "ha be"),
    );
    robot.shell_mut().set_pointer_source(PointerSource::Touch);
    robot.click_at(AT.x + before, AT.y + 6.0);
    robot.wait_for_motion();
    let caret = state.selection();
    assert!(caret.collapsed(), "a tap puts the caret");
    let handle = lower_handle(&mut robot);
    drag(&mut robot, beside(handle, BESIDE), 0.0);
    assert_eq!(state.selection(), caret, "a press beside the handle");
    drag(&mut robot, beside(handle, BESIDE), step);
    assert_eq!(state.selection().start, caret.start + "ha be".len());
}
