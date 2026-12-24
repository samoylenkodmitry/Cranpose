// The small controls under a resting finger: what they draw and what they do.

use std::{cell::Cell, rc::Rc, time::Duration};

use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_liquid::prelude::*;
use cranpose_testing::create_headless_robot_test;
use cranpose_ui::{Column, ColumnSpec, Indication, Modifier, Point, execute_draw_commands};
use cranpose_ui_graphics::{Brush, Color, DrawPrimitive};

use crate::reader::{FRAME_NANOS, Robot, boxes, capsules_at, hold, middle, nodes, slide, tap_node};

fn robot(mode: SchemeMode, content: impl FnMut() + 'static) -> Robot {
    let mut content = content;
    let mut robot = create_headless_robot_test(400, 200, move || {
        LiquidTheme(LiquidThemeSpec::system(mode), &mut content);
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    robot
}

type Slot<T> = Rc<Cell<Option<MutableState<T>>>>;

// A stepper from 0 to 1 by tenths at `start`, with its value.
pub(crate) fn stepper(start: f32) -> (Robot, MutableState<f32>) {
    let slot: Slot<f32> = Rc::default();
    let captured = Rc::clone(&slot);
    let robot = robot(SchemeMode::Light, move || {
        let value = rememberMutableStateOf(move || start);
        captured.set(Some(value));
        LiquidStepper(
            Modifier::empty(),
            value.get(),
            0.0..=1.0,
            0.1,
            move |next| value.set(next),
        );
    });
    let value = slot.take().expect("the composition remembered the value");
    (robot, value)
}

#[test]
fn a_held_half_of_a_stepper_steps_every_half_second_and_not_on_release() {
    let (mut robot, value) = stepper(0.5);
    let plus = middle(&mut robot, "Increment");
    robot.mouse_move(plus.x, plus.y);
    robot.mouse_down();
    robot.wait_for_idle();
    assert_eq!(value.get(), 0.5, "the press alone steps nothing");
    robot.wait_until(Duration::from_secs(5), |_| value.get() > 0.65);
    let held = value.get();
    robot.mouse_up();
    robot.wait_for_idle();
    assert_eq!(value.get(), held, "the release adds a step");
    tap_node(&mut robot, "Increment");
    assert!((value.get() - held - 0.1).abs() < 1e-4, "{}", value.get());
}

#[test]
fn a_tap_steps_after_a_held_finger_left_the_stepper() {
    let (mut robot, value) = stepper(0.0);
    let plus = middle(&mut robot, "Increment");
    robot.mouse_move(plus.x, plus.y);
    robot.mouse_down();
    robot.wait_until(Duration::from_secs(5), |_| value.get() > 0.05);
    slide(&mut robot, plus, Point::new(plus.x, plus.y + 90.0));
    let held = value.get();
    robot.mouse_up();
    robot.wait_for_idle();
    assert_eq!(value.get(), held, "the finger lifts beside the stepper");
    tap_node(&mut robot, "Increment");
    assert!((value.get() - held - 0.1).abs() < 1e-4, "{}", value.get());
}

#[test]
fn a_held_half_of_a_stepper_is_darker_than_the_other() {
    let (mut robot, _) = stepper(0.5);
    let (minus, plus) = (
        middle(&mut robot, "Decrement"),
        middle(&mut robot, "Increment"),
    );
    let fill = |robot: &mut Robot, at: Point| capsules_at(robot, at).pop().expect("a fill");
    let rest = fill(&mut robot, plus);
    assert_eq!(rest, fill(&mut robot, minus), "one capsule at rest");
    robot.mouse_move(plus.x, plus.y);
    robot.mouse_down();
    robot.wait_for_idle();
    let ((right, held), (left, other)) = (fill(&mut robot, plus), fill(&mut robot, minus));
    assert_eq!(other, rest.1);
    assert!(held.a() > rest.1.a() * 1.5, "{:?} became {held:?}", rest.1);
    assert_eq!((left.x, right.x), (rest.0.x, left.x + left.width));
    robot.mouse_up();
    robot.wait_for_idle();
    assert_eq!(rest, fill(&mut robot, plus));
}

#[test]
fn a_press_shows_a_pill_in_its_part_of_a_control_group_for_a_moment() {
    let mut robot = robot(SchemeMode::Light, || {
        LiquidControlGroup(Modifier::empty().width(300.0), |scope| {
            scope.button("Previous", || {});
            scope.button("Next", || {});
        });
    });
    let (previous, next) = (middle(&mut robot, "Previous"), middle(&mut robot, "Next"));
    let group = capsules_at(&mut robot, previous);
    assert_eq!(group.len(), 1, "the group's own capsule alone");
    hold(&mut robot, previous.x, previous.y, 100);
    let (early, color) = capsules_at(&mut robot, previous)[1];
    assert!(color.a() > 0.3 && color.a() < 0.8, "{color:?}");
    assert_eq!(capsules_at(&mut robot, next), group);
    robot.advance_time(4 * FRAME_NANOS);
    let (late, color) = capsules_at(&mut robot, previous)[1];
    assert!(color.a() > 0.8, "{color:?}");
    assert!(late.width > early.width && late.width <= 146.0, "{late:?}");
    // The finger still rests, and the pill is gone.
    robot.wait_for_motion();
    assert_eq!(capsules_at(&mut robot, previous), group);
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(capsules_at(&mut robot, previous), group);
}

// Five pages at the third one, with the page.
fn pages() -> (Robot, MutableState<usize>, Point) {
    let slot: Slot<usize> = Rc::default();
    let captured = Rc::clone(&slot);
    let mut robot = robot(SchemeMode::Light, move || {
        let page = rememberMutableStateOf(|| 2_usize);
        captured.set(Some(page));
        LiquidPageControl(
            Modifier::empty().offset(100.0, 80.0),
            5,
            page.get(),
            move |next| {
                page.set(next);
            },
        );
    });
    let page = slot.take().expect("the composition remembered the page");
    let bounds = nodes(&mut robot)
        .into_iter()
        .find(|node| node.state_description.as_deref() == Some("3 / 5"))
        .expect("the page control reads page 3 of 5")
        .layout_bounds;
    let center = Point::new(
        bounds.x + bounds.width * 0.5,
        bounds.y + bounds.height * 0.5,
    );
    (robot, page, center)
}

#[test]
fn a_held_page_control_turns_a_page_for_each_dot_of_the_way() {
    let (mut robot, page, center) = pages();
    hold(&mut robot, center.x, center.y, 300);
    assert_eq!(page.get(), 2, "a resting finger turns no page");
    let ahead = |points: f32| Point::new(center.x + points, center.y);
    slide(&mut robot, center, ahead(17.0));
    assert_eq!(page.get(), 2, "less than a dot of the way");
    slide(&mut robot, ahead(17.0), ahead(18.0));
    assert_eq!(page.get(), 3);
    slide(&mut robot, ahead(18.0), ahead(90.0));
    assert_eq!(page.get(), 4, "the last page");
    slide(&mut robot, ahead(90.0), ahead(-36.0));
    assert_eq!(page.get(), 0);
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(page.get(), 0, "the release turns a page");
}

#[test]
fn a_held_page_control_shows_a_capsule_until_the_finger_lifts() {
    let (mut robot, _, center) = pages();
    let layers = |robot: &mut Robot| {
        boxes(robot, |node| {
            let layer = node.node_data.modifier_slices().graphics_layer();
            layer
                .filter(|layer| layer.backdrop_effect.is_some())
                .map(|_| node.rect.size())
                .into_iter()
                .collect()
        })
    };
    assert_eq!(layers(&mut robot), []);
    hold(&mut robot, center.x, center.y, 400);
    let shown = layers(&mut robot);
    assert_eq!(shown.len(), 1);
    // Layout rounds to whole pixels at this density.
    assert!((shown[0].width - 325.0 / 3.0).abs() < 0.5, "{shown:?}");
    assert!((shown[0].height - 77.0 / 3.0).abs() < 0.5, "{shown:?}");
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(layers(&mut robot), []);
}

// The framework's gray overlay is for controls without a look of their own.
#[test]
fn no_control_shows_the_default_overlay_under_a_finger() {
    let overlay = Indication::default().pressed();
    let mut robot = robot(SchemeMode::Light, || {
        Column(Modifier::empty(), ColumnSpec::default(), || {
            LiquidColorWell(Modifier::empty(), "Card color", Color::RED, || {});
            LiquidPageControl(Modifier::empty(), 5, 2, |_| {});
            LiquidStepper(Modifier::empty(), 0.5, 0.0..=1.0, 0.1, |_| {});
        });
    });
    let controls: Vec<Point> = nodes(&mut robot)
        .iter()
        .filter(|node| node.clickable)
        .map(|node| {
            let bounds = node.target_bounds();
            Point::new(
                bounds.x + bounds.width * 0.5,
                bounds.y + bounds.height * 0.5,
            )
        })
        .collect();
    assert_eq!(controls.len(), 4, "{controls:?}");
    for at in controls {
        robot.mouse_move(at.x, at.y);
        robot.mouse_down();
        robot.wait_for_idle();
        let fills = boxes(&mut robot, |node| {
            let commands = node.node_data.modifier_slices().draw_commands();
            execute_draw_commands(commands, node.rect.size())
                .into_iter()
                .filter_map(|primitive| match primitive {
                    DrawPrimitive::Rect {
                        brush: Brush::Solid(color),
                        ..
                    }
                    | DrawPrimitive::RoundRect {
                        brush: Brush::Solid(color),
                        ..
                    } => Some(color),
                    _ => None,
                })
                .collect()
        });
        assert!(
            !fills.iter().any(|&fill| Some(fill) == overlay),
            "{at:?} shows {fills:?}"
        );
        robot.mouse_up();
        robot.wait_for_idle();
    }
}
