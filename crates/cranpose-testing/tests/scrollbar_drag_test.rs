//! Drags of a scrollbar's thumb through the headless robot, with a window
//! whose size changes on the way.

use std::{cell::RefCell, rc::Rc};

use cranpose_foundation::lazy::{LazyListScope, LazyListState};
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    Alignment, Box, BoxSpec, Column, ColumnSpec, HorizontalScrollbar, LazyColumn, LazyColumnSpec,
    Modifier, Row, RowSpec, ScrollState, Scrollbar, ScrollbarSpec, Size, VerticalScrollbar,
    rememberLazyListState,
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

// The thumb is 24 points long on a track of 200, so it travels 176. The
// pointer holds it 5 points from its start.
fn assert_the_thumb_stays_under_the_pointer(axis: Axis) {
    let (mut robot, scroll) = scrolled_content(axis);
    let end = CONTENT - 200.0;
    let expect_at = |robot: &mut Robot, to: f32, content: f32| {
        move_along(robot, axis, to);
        let value = scroll.value();
        assert!(
            (value - content).abs() < 1.0,
            "{axis:?}: the pointer at {to} holds the content at {value}, not at {content}"
        );
    };
    expect_at(&mut robot, 5.0, 0.0);
    robot.mouse_down();
    expect_at(&mut robot, 93.0, end / 2.0);
    expect_at(&mut robot, 230.0, end);
    expect_at(&mut robot, 185.0, end);
    expect_at(&mut robot, 93.0, end / 2.0);
    expect_at(&mut robot, -40.0, 0.0);
    expect_at(&mut robot, 2.0, 0.0);
    expect_at(&mut robot, 93.0, end / 2.0);
    robot.mouse_up();
}

#[test]
fn a_vertical_thumb_comes_back_under_the_pointer_from_past_both_ends() {
    assert_the_thumb_stays_under_the_pointer(Axis::Vertical);
}

#[test]
fn a_horizontal_thumb_comes_back_under_the_pointer_from_past_both_ends() {
    assert_the_thumb_stays_under_the_pointer(Axis::Horizontal);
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

fn lazy_scrolled_content(reverse_layout: bool) -> (Robot, LazyListState) {
    let captured: Rc<RefCell<Option<LazyListState>>> = Rc::default();
    let installed = Rc::clone(&captured);
    let robot = create_headless_robot_test(WINDOW.0, WINDOW.1, move || {
        let state = rememberLazyListState();
        *installed.borrow_mut() = Some(state);
        Box(
            Modifier::empty().fill_max_size(),
            BoxSpec::default(),
            move || {
                LazyColumn(
                    Modifier::empty().fill_max_size(),
                    state,
                    LazyColumnSpec::new().reverse_layout(reverse_layout),
                    |scope| {
                        scope.items(40, |_| {
                            Box(
                                Modifier::empty().fill_max_width().height(50.0),
                                BoxSpec::default(),
                                || {},
                            );
                        });
                    },
                );
                Scrollbar(
                    Modifier::empty()
                        .align(Alignment::CENTER_END)
                        .fill_max_height()
                        .width(24.0),
                    state,
                    Axis::Vertical,
                    ScrollbarSpec::default().thickness(6.0),
                );
            },
        );
    });
    let state = (*captured.borrow()).expect("lazy list composed");
    (robot, state)
}

#[test]
fn lazy_column_scrollbar_drags_forward_and_survives_horizontal_drift() {
    let (mut robot, state) = lazy_scrolled_content(false);
    robot.mouse_move(188.0, 10.0);
    robot.mouse_down();
    robot.wait_for_idle();
    // Drift left out of the scrollbar strip while pulling downward.
    robot.mouse_move(120.0, 100.0);
    robot.wait_for_idle();
    let mid = state.first_visible_item_index_non_reactive();
    assert!(
        mid >= 10,
        "dragging lazy scrollbar down scrolled to item {mid}"
    );
    robot.mouse_move(80.0, 190.0);
    robot.wait_for_idle();
    let end = state.first_visible_item_index_non_reactive();
    assert!(end > mid, "continuing drag advanced from {mid} to {end}");
    robot.mouse_up();
    robot.wait_for_idle();
}

#[test]
fn lazy_column_reverse_layout_scrollbar_drags_up_toward_older_items() {
    let (mut robot, state) = lazy_scrolled_content(true);
    robot.mouse_move(188.0, 190.0);
    robot.mouse_down();
    robot.wait_for_idle();
    robot.mouse_move(140.0, 90.0);
    robot.wait_for_idle();
    let mid = state.first_visible_item_index_non_reactive();
    assert!(
        mid >= 10,
        "dragging reverse_layout scrollbar up scrolled to item {mid}"
    );
    robot.mouse_move(140.0, 10.0);
    robot.wait_for_idle();
    let top = state.first_visible_item_index_non_reactive();
    assert!(top > mid, "continuing drag up reached {top} past {mid}");
    robot.mouse_up();
    robot.wait_for_idle();
}
