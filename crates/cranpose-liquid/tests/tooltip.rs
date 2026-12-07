//! `LiquidTooltipBox` through the headless robot: the tooltip shows while
//! the pointer rests on its control, while the control has keyboard focus,
//! and for a moment after a long press that does not click the control; a
//! screen reader asks for it by name; and it sits above the control, inside
//! the window, below it and the pointer at the top, or beside it if short.

use std::{cell::Cell, rc::Rc};

use cranpose_liquid::prelude::*;
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, FocusRequester, Modifier, Point, Rect, Size};

use crate::reader::{hold, long_press_action};

const WIDTH: f32 = 300.0;
const CONTROL: f32 = 48.0;
// The control and 24 points more: too short for a tooltip below it.
const SHORT_HEIGHT: u16 = 72;

struct Screen {
    robot: RobotTestRule<TestRenderer>,
    clicks: Rc<Cell<u32>>,
    control: FocusRequester,
    other: FocusRequester,
}

/// A control with a tooltip at `at`, and another control below.
fn screen(at: Point) -> Screen {
    screen_of_height(at, 300)
}

fn screen_of_height(at: Point, height: u32) -> Screen {
    let clicks = Rc::new(Cell::new(0));
    let (control, other) = (FocusRequester::new(), FocusRequester::new());
    let (clicked, built, built_other) = (Rc::clone(&clicks), control.clone(), other.clone());
    let mut robot = create_headless_robot_test(WIDTH as u32, height, move || {
        let clicked = Rc::clone(&clicked);
        let built = built.clone();
        let built_other = built_other.clone();
        LiquidTheme(LiquidThemeSpec::default(), move || {
            let clicked = Rc::clone(&clicked);
            let built = built.clone();
            let built_other = built_other.clone();
            Column(
                Modifier::empty().padding_each(at.x, at.y, 0.0, 0.0),
                ColumnSpec::default(),
                move || {
                    let clicked = Rc::clone(&clicked);
                    let built = built.clone();
                    LiquidTooltipBox("Delete", "Show tooltip", Modifier::empty(), move || {
                        let clicked = Rc::clone(&clicked);
                        Box(
                            Modifier::empty()
                                .size(Size::new(CONTROL, CONTROL))
                                .focus_requester(&built)
                                .clickable(move |_| clicked.set(clicked.get() + 1)),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                    Box(
                        Modifier::empty()
                            .size(Size::new(CONTROL, CONTROL))
                            .focus_requester(&built_other)
                            .focus_target(),
                        BoxSpec::default(),
                        || {},
                    );
                },
            );
        });
    });
    robot.wait_for_idle();
    Screen {
        robot,
        clicks,
        control,
        other,
    }
}

impl Screen {
    fn tooltip(&mut self) -> Option<Rect> {
        self.robot.find_by_text("Delete").bounds()
    }
}

const BELOW_TOP: Point = Point { x: 100.0, y: 100.0 };

fn control_center(at: Point) -> Point {
    Point::new(at.x + CONTROL / 2.0, at.y + CONTROL / 2.0)
}

#[test]
fn the_tooltip_shows_while_the_pointer_rests_on_the_control() {
    let mut screen = screen(BELOW_TOP);
    assert!(screen.tooltip().is_none());
    let center = control_center(BELOW_TOP);
    screen.robot.mouse_move(center.x, center.y);
    screen.robot.wait_for_idle();
    assert!(screen.tooltip().is_some());
    screen.robot.mouse_move(5.0, 290.0);
    screen.robot.wait_for_idle();
    assert!(screen.tooltip().is_none());
}

#[test]
fn the_tooltip_shows_while_the_control_has_keyboard_focus() {
    let mut screen = screen(BELOW_TOP);
    screen.control.request_focus().expect("composed control");
    screen.robot.wait_for_idle();
    assert!(screen.tooltip().is_some());
    screen.other.request_focus().expect("composed control");
    screen.robot.wait_for_idle();
    assert!(screen.tooltip().is_none());
}

#[test]
fn a_long_press_shows_the_tooltip_for_a_moment_without_a_click() {
    let mut screen = screen(BELOW_TOP);
    let center = control_center(BELOW_TOP);
    hold(&mut screen.robot, center.x, center.y, 600);
    screen.robot.mouse_up();
    // Away from the control, so hover does not keep it.
    screen.robot.mouse_move(5.0, 290.0);
    screen.robot.wait_for_idle();
    assert!(screen.tooltip().is_some());
    assert_eq!(screen.clicks.get(), 0, "the long press did not click");
    screen.robot.wait_for_motion();
    assert!(
        screen.tooltip().is_none(),
        "the tooltip went after its time"
    );
}

#[test]
fn a_tap_clicks_the_control() {
    let mut screen = screen(BELOW_TOP);
    let center = control_center(BELOW_TOP);
    screen.robot.click_at(center.x, center.y);
    assert_eq!(screen.clicks.get(), 1);
}

#[test]
fn a_screen_reader_asks_for_the_tooltip_by_name() {
    let mut screen = screen(BELOW_TOP);
    screen.robot.shell_mut().set_semantics_enabled(true);
    screen.robot.wait_for_idle();
    let action = long_press_action(&mut screen.robot, "Show tooltip");
    assert!(action.invoke());
    screen.robot.wait_for_idle();
    assert!(screen.tooltip().is_some());
}

fn tooltip_at(at: Point) -> Rect {
    let mut screen = screen(at);
    screen.control.request_focus().expect("composed control");
    screen.robot.wait_for_idle();
    screen
        .tooltip()
        .expect("the focused control shows its tooltip")
}

#[test]
fn the_tooltip_sits_above_its_control_and_centred_on_it() {
    let tooltip = tooltip_at(BELOW_TOP);
    assert!(tooltip.y + tooltip.height <= BELOW_TOP.y, "{tooltip:?}");
    let center = control_center(BELOW_TOP);
    assert!(
        (tooltip.x + tooltip.width / 2.0 - center.x).abs() < 1.0,
        "{tooltip:?}"
    );
}

#[test]
fn the_tooltip_stays_inside_the_window_and_goes_below_at_its_top() {
    let corner = Point::new(WIDTH - CONTROL, 0.0);
    let tooltip = tooltip_at(corner);
    assert!(tooltip.x + tooltip.width <= WIDTH, "{tooltip:?}");
    assert!(tooltip.y >= CONTROL, "below the control: {tooltip:?}");
}

// The tooltip of the control in the window's top right corner, shown by the
// pointer resting at the control's bottom edge.
fn hovered_corner_tooltip(height: u32) -> (Rect, Point) {
    let corner = Point::new(WIDTH - CONTROL, 0.0);
    let mut screen = screen_of_height(corner, height);
    let pointer = Point::new(corner.x + CONTROL / 2.0, CONTROL - 1.0);
    screen.robot.mouse_move(pointer.x, pointer.y);
    screen.robot.wait_for_idle();
    let tooltip = screen
        .tooltip()
        .expect("the control under the pointer shows its tooltip");
    (tooltip, pointer)
}

#[test]
fn a_tooltip_below_its_control_stays_clear_of_the_pointer() {
    let (tooltip, pointer) = hovered_corner_tooltip(300);
    // A system arrow reaches about 20 points below its tip.
    assert!(tooltip.y >= pointer.y + 20.0, "{tooltip:?}");
}

#[test]
fn a_tooltip_in_a_window_too_short_for_it_below_sits_beside_its_control() {
    let height = f32::from(SHORT_HEIGHT);
    let (tooltip, pointer) = hovered_corner_tooltip(u32::from(SHORT_HEIGHT));
    assert!(
        tooltip.y >= 0.0 && tooltip.y + tooltip.height <= height,
        "{tooltip:?}"
    );
    assert!(
        tooltip.x + tooltip.width < pointer.x - CONTROL / 2.0,
        "{tooltip:?}"
    );
}
