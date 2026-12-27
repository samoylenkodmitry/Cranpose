//! Drags of a scrollbar's thumb through the headless robot, with a window
//! whose size changes on the way.

use std::{cell::RefCell, rc::Rc};

use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    Box, BoxSpec, Column, ColumnSpec, HorizontalScrollbar, Modifier, Row, RowSpec, ScrollState,
    Size, VerticalScrollbar,
};
use cranpose_ui_layout::Axis;

const WINDOW: (u32, u32) = (200, 200);
const CONTENT: f32 = 2000.0;

type Robot = RobotTestRule<TestRenderer>;

// 2,000 points of content along `axis` under a scrollbar 10 points thick that
// fills the near edge of the window.
fn scrolled_content(axis: Axis) -> (Robot, ScrollState) {
    let captured: Rc<RefCell<Option<ScrollState>>> = Rc::default();
    let installed = Rc::clone(&captured);
    let robot = create_headless_robot_test(WINDOW.0, WINDOW.1, move || {
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        *installed.borrow_mut() = Some(scroll);
        Box(
            Modifier::empty().fill_max_size(),
            BoxSpec::default(),
            move || {
                let filled = Modifier::empty().fill_max_size();
                if axis.is_vertical() {
                    Column(
                        filled.vertical_scroll(scroll, false),
                        ColumnSpec::default(),
                        || content(Size::new(100.0, CONTENT)),
                    );
                    VerticalScrollbar(Modifier::empty().width(10.0).fill_max_height(), scroll);
                } else {
                    Row(
                        filled.horizontal_scroll(scroll, false),
                        RowSpec::default(),
                        || content(Size::new(CONTENT, 100.0)),
                    );
                    HorizontalScrollbar(Modifier::empty().height(10.0).fill_max_width(), scroll);
                }
            },
        );
    });
    let scroll = (*captured.borrow()).expect("the content is composed");
    (robot, scroll)
}

fn content(size: Size) {
    Box(Modifier::empty().size(size), BoxSpec::default(), || {});
}

fn move_along(robot: &mut Robot, axis: Axis, to: f32) {
    if axis.is_vertical() {
        robot.mouse_move(5.0, to);
    } else {
        robot.mouse_move(to, 5.0);
    }
    robot.wait_for_idle();
}

fn assert_a_drag_outlives_a_new_length(axis: Axis) {
    let (mut robot, scroll) = scrolled_content(axis);
    move_along(&mut robot, axis, 5.0);
    robot.mouse_down();
    move_along(&mut robot, axis, 45.0);
    let dragged = scroll.value();
    assert!(dragged > 0.0, "{axis:?}: the thumb scrolls the content");

    robot.set_viewport(150, 150);
    robot.wait_for_idle();
    move_along(&mut robot, axis, 65.0);
    let after_resize = scroll.value();
    assert!(
        after_resize > dragged,
        "{axis:?}: the drag goes on in a shorter window: {dragged} to {after_resize}"
    );

    // The thumb ends at the end of the shorter track.
    move_along(&mut robot, axis, 149.0);
    let end = CONTENT - 150.0;
    assert!(
        (scroll.value() - end).abs() < 0.5,
        "{axis:?}: the end of the track is the end of the content: {} of {end}",
        scroll.value()
    );

    robot.mouse_up();
    move_along(&mut robot, axis, 20.0);
    assert!(
        (scroll.value() - end).abs() < 0.5,
        "{axis:?}: a released thumb stays"
    );
}

#[test]
fn a_vertical_drag_goes_on_when_the_window_gets_shorter() {
    assert_a_drag_outlives_a_new_length(Axis::Vertical);
}

#[test]
fn a_horizontal_drag_goes_on_when_the_window_gets_narrower() {
    assert_a_drag_outlives_a_new_length(Axis::Horizontal);
}

#[test]
fn a_press_on_a_shorter_track_jumps_by_its_new_length() {
    let (mut robot, scroll) = scrolled_content(Axis::Vertical);
    robot.set_viewport(200, 100);
    robot.wait_for_idle();
    move_along(&mut robot, Axis::Vertical, 50.0);
    robot.mouse_down();
    robot.wait_for_idle();
    let middle = (CONTENT - 100.0) / 2.0;
    assert!(
        (scroll.value() - middle).abs() < 1.0,
        "the middle of the track is the middle of the content: {} of {middle}",
        scroll.value()
    );
    robot.mouse_up();
}
