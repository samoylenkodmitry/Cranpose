//! `Modifier::on_long_press` through the headless robot: a press that rests
//! long enough fires it and keeps the button inside from clicking, a tap
//! clicks the button only, a press that moves first does neither, and a
//! screen reader asks for it by name. `Modifier::drag_after_long_press`
//! follows the held press to its end.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use cranpose_testing::{
    RobotTestRule, TestRenderer, create_headless_robot_test, robot_assertions::find_semantics_node,
};
use cranpose_ui::{
    Box, BoxSpec, DragAfterLongPress, Modifier, Point, PointerButton, PointerId, Size,
};

const LABEL: &str = "Show details";

struct Screen {
    robot: RobotTestRule<TestRenderer>,
    long_presses: Rc<Cell<u32>>,
    clicks: Rc<Cell<u32>>,
}

/// A clickable button inside a box that takes a long press.
fn screen() -> Screen {
    let long_presses = Rc::new(Cell::new(0));
    let clicks = Rc::new(Cell::new(0));
    let (pressed, clicked) = (Rc::clone(&long_presses), Rc::clone(&clicks));
    let mut robot = create_headless_robot_test(300, 200, move || {
        let pressed = Rc::clone(&pressed);
        let clicked = Rc::clone(&clicked);
        Box(
            Modifier::empty().on_long_press(LABEL, move || pressed.set(pressed.get() + 1)),
            BoxSpec::default(),
            move || {
                let clicked = Rc::clone(&clicked);
                Box(
                    Modifier::empty()
                        .size(Size::new(100.0, 50.0))
                        .clickable(move |_| clicked.set(clicked.get() + 1)),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    robot.wait_for_idle();
    Screen {
        robot,
        long_presses,
        clicks,
    }
}

impl Screen {
    /// Presses the button, holds it for `held_millis` in frames, moves it
    /// by `moved`, and lets go.
    fn press(&mut self, held_millis: u64, moved: f32) {
        self.robot.mouse_move(50.0, 25.0);
        self.robot.mouse_down();
        if moved > 0.0 {
            self.robot.mouse_move(50.0 + moved, 25.0);
        }
        for _ in 0..held_millis / 50 {
            self.robot.advance_time(50_000_000);
        }
        self.robot.mouse_up();
        self.robot.wait_for_idle();
    }
}

#[test]
fn a_rested_press_long_presses_and_the_button_inside_does_not_click() {
    let mut screen = screen();
    screen.press(600, 0.0);
    assert_eq!(screen.long_presses.get(), 1);
    assert_eq!(screen.clicks.get(), 0);
}

#[test]
fn a_tap_clicks_the_button_only() {
    let mut screen = screen();
    screen.press(100, 0.0);
    assert_eq!(screen.long_presses.get(), 0);
    assert_eq!(screen.clicks.get(), 1);
}

#[test]
fn a_press_that_moves_first_does_not_long_press() {
    let mut screen = screen();
    screen.press(600, 30.0);
    assert_eq!(screen.long_presses.get(), 0);
}

#[test]
fn a_screen_reader_long_presses_by_name() {
    let mut screen = screen();
    screen.robot.shell_mut().set_semantics_enabled(true);
    screen.robot.wait_for_idle();
    let tree = screen
        .robot
        .shell_mut()
        .semantics_tree()
        .expect("semantics");
    let node = find_semantics_node(tree.root(), &|node| node.details().on_long_click.is_some())
        .expect("the box offers its long press");
    assert_eq!(node.details().on_long_click_label.as_deref(), Some(LABEL));
    let action = node.details().on_long_click.clone().expect("long press");
    assert!(action.invoke());
    assert_eq!(screen.long_presses.get(), 1);
}

#[test]
fn a_long_press_beside_a_click_on_one_control_does_not_click() {
    let long_presses = Rc::new(Cell::new(0));
    let clicks = Rc::new(Cell::new(0));
    let (pressed, clicked) = (Rc::clone(&long_presses), Rc::clone(&clicks));
    let robot = create_headless_robot_test(300, 200, move || {
        let pressed = Rc::clone(&pressed);
        let clicked = Rc::clone(&clicked);
        Box(
            Modifier::empty()
                .size(Size::new(100.0, 50.0))
                .clickable(move |_| clicked.set(clicked.get() + 1))
                .on_long_press(LABEL, move || pressed.set(pressed.get() + 1)),
            BoxSpec::default(),
            || {},
        );
    });
    let mut screen = Screen {
        robot,
        long_presses,
        clicks,
    };
    screen.robot.wait_for_idle();
    screen.press(600, 0.0);
    assert_eq!(screen.long_presses.get(), 1);
    assert_eq!(screen.clicks.get(), 0);
    screen.press(100, 0.0);
    assert_eq!(screen.clicks.get(), 1, "a tap still clicks");
}

#[test]
fn a_rested_press_of_a_pointer_that_is_not_the_primary_one_long_presses_too() {
    // A controller of a headset has a pointer id of its own
    let mut screen = screen();
    let hand = PointerId(1);
    screen
        .robot
        .shell_mut()
        .independent_pointer_moved(hand, 50.0, 25.0);
    screen
        .robot
        .shell_mut()
        .independent_pointer_pressed(hand, PointerButton::Primary);
    for _ in 0..12 {
        screen.robot.advance_time(50_000_000);
    }
    screen
        .robot
        .shell_mut()
        .independent_pointer_released(hand, PointerButton::Primary);
    screen.robot.wait_for_idle();
    assert_eq!(screen.long_presses.get(), 1);
    assert_eq!(screen.clicks.get(), 0);
}

#[test]
fn a_long_press_inside_another_one_takes_the_press_alone() {
    let outer = Rc::new(Cell::new(0));
    let inner = Rc::new(Cell::new(0));
    let (outer_count, inner_count) = (Rc::clone(&outer), Rc::clone(&inner));
    let mut robot = create_headless_robot_test(300, 200, move || {
        let outer = Rc::clone(&outer_count);
        let inner = Rc::clone(&inner_count);
        Box(
            Modifier::empty().on_long_press("Outer", move || outer.set(outer.get() + 1)),
            BoxSpec::default(),
            move || {
                let inner = Rc::clone(&inner);
                Box(
                    Modifier::empty()
                        .size(Size::new(100.0, 50.0))
                        .on_long_press("Inner", move || inner.set(inner.get() + 1)),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    robot.wait_for_idle();
    robot.mouse_move(50.0, 25.0);
    robot.mouse_down();
    for _ in 0..20 {
        robot.advance_time(50_000_000);
    }
    robot.mouse_up();
    robot.wait_for_idle();
    assert_eq!((inner.get(), outer.get()), (1, 0));
}

/// A 100 by 50 box that records the drag after its long press of 200 ms.
fn dragged() -> (
    RobotTestRule<TestRenderer>,
    Rc<RefCell<Vec<DragAfterLongPress>>>,
) {
    let steps = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&steps);
    let mut robot = create_headless_robot_test(300, 200, move || {
        let record = Rc::clone(&record);
        Box(
            Modifier::empty()
                .size(Size::new(100.0, 50.0))
                .drag_after_long_press(Duration::from_millis(200), move |step| {
                    record.borrow_mut().push(step);
                }),
            BoxSpec::default(),
            || {},
        );
    });
    robot.wait_for_idle();
    robot.mouse_move(50.0, 25.0);
    robot.mouse_down();
    for _ in 0..5 {
        robot.advance_time(50_000_000);
    }
    (robot, steps)
}

#[test]
fn a_long_press_drags_until_it_lifts_outside_the_control() {
    let (mut robot, steps) = dragged();
    robot.mouse_move(250.0, 150.0);
    robot.mouse_up();
    robot.mouse_move(20.0, 20.0);
    robot.wait_for_idle();
    let (start, end) = (Point::new(50.0, 25.0), Point::new(250.0, 150.0));
    assert_eq!(
        *steps.borrow(),
        [
            DragAfterLongPress::Start(start),
            DragAfterLongPress::Drag(end),
            DragAfterLongPress::End(end),
        ]
    );
}

#[test]
fn a_cancelled_press_ends_the_drag_after_a_long_press() {
    let (mut robot, steps) = dragged();
    robot.shell_mut().cancel_gesture();
    robot.mouse_up();
    robot.wait_for_idle();
    assert_eq!(
        *steps.borrow(),
        [
            DragAfterLongPress::Start(Point::new(50.0, 25.0)),
            DragAfterLongPress::Cancel,
        ]
    );
}
