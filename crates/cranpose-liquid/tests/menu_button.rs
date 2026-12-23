// `LiquidMenuIconButton` with its `LiquidMenu` through the headless robot: a
// tap opens the menu; a hold of half a second opens it under the press, which
// then slides onto an action and runs it by its lift; a lift without a slide
// keeps the menu open.

use std::rc::Rc;

use cranpose_core::{mutableStateOf, remember};
use cranpose_liquid::prelude::*;
use cranpose_ui::{
    Modifier, Point, Rect,
    widgets::{Box, BoxSpec},
};

use crate::reader::{Log, Robot, hold, liquid_screen, middle, node, nodes, slide, tap, tap_node};

const BUTTON: Rect = Rect {
    x: 340.0,
    y: 20.0,
    width: 40.0,
    height: 40.0,
};

// A round button whose menu holds List and Grid, near the top right corner of
// a 400 by 800 window.
fn button() -> (Robot, Log) {
    liquid_screen(|log| {
        let log = Rc::clone(log);
        let open = remember(|| mutableStateOf(false)).with(|open| *open);
        let gesture = rememberLiquidMenuGesture();
        let trigger = gesture.clone();
        Box(
            Modifier::empty().offset(BUTTON.x, BUTTON.y),
            BoxSpec::default(),
            move || {
                LiquidMenuIconButton(
                    Modifier::empty().content_description("More"),
                    GlassButtonSpec::glass(),
                    BUTTON.width,
                    open.get(),
                    trigger.clone(),
                    move || open.set(true),
                    icons::MORE_HORIZ,
                );
            },
        );
        LiquidMenu(
            open.get(),
            BUTTON,
            LiquidMenuSpec::default(),
            Vec::new(),
            gesture,
            move || open.set(false),
            |scope| {
                for (label, entry) in [("List", "list"), ("Grid", "grid")] {
                    let log = Rc::clone(&log);
                    scope.item(LiquidMenuItem::new(label), move || {
                        log.borrow_mut().push(entry);
                    });
                }
            },
        );
    })
}

fn is_open(robot: &mut Robot) -> bool {
    nodes(robot)
        .iter()
        .any(|node| node.label.as_deref() == Some("Grid"))
}

#[test]
fn a_tap_opens_the_menu_and_a_tap_on_an_action_runs_it() {
    let (mut robot, log) = button();
    tap(&mut robot, 360.0, 40.0);
    robot.wait_for_motion();
    assert!(is_open(&mut robot), "a tap opens the menu");
    tap_node(&mut robot, "List");
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["list"]);
    assert!(!is_open(&mut robot), "the menu closed");
}

#[test]
fn a_hold_opens_the_menu_and_slides_onto_an_action() {
    let (mut robot, log) = button();
    hold(&mut robot, 360.0, 40.0, 600);
    robot.wait_for_motion();
    assert!(is_open(&mut robot), "the menu opens under the press");
    let grid = middle(&mut robot, "Grid");
    slide(&mut robot, Point::new(360.0, 40.0), grid);
    assert!(log.borrow().is_empty(), "a slide runs nothing");
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(*log.borrow(), ["grid"], "the lift runs the action below it");
    assert!(!is_open(&mut robot), "the menu closed");
}

#[test]
fn a_hold_without_a_slide_leaves_the_menu_open() {
    let (mut robot, log) = button();
    hold(&mut robot, 360.0, 40.0, 600);
    robot.wait_for_motion();
    robot.mouse_up();
    robot.wait_for_motion();
    assert!(log.borrow().is_empty(), "no action ran");
    assert!(is_open(&mut robot), "the menu stays open");
}

// The labels of a menu with a checked row stand past the columns of the check
// and the icon, 88 points from the panel's side, on rows 42 points tall.
#[test]
fn a_menu_leaves_columns_for_its_checks_and_icons() {
    let (mut robot, _) = liquid_screen(|_| {
        LiquidMenu(
            true,
            BUTTON,
            LiquidMenuSpec::default(),
            Vec::new(),
            rememberLiquidMenuGesture(),
            || {},
            |scope| {
                for label in ["List", "Grid"] {
                    let row = LiquidMenuItem::new(label).icon(icons::MORE_HORIZ);
                    scope.item(row.checked(label == "Grid"), || {});
                }
            },
        );
    });
    robot.wait_for_motion();
    let places = ["List", "Grid"].map(|label| {
        let row = node(&mut robot, label).target_bounds();
        let text = robot.find_by_text(label).bounds().expect("a label");
        (text.x - row.x, row.y, row.height)
    });
    for (indent, _, height) in places {
        assert!((indent - 88.0).abs() < 0.5, "{places:?}");
        assert!((42.0..=43.0).contains(&height), "{places:?}");
    }
    assert!(
        (places[1].1 - places[0].1 - places[0].2).abs() < 0.5,
        "{places:?}"
    );
}
