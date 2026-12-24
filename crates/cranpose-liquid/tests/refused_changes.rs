//! A control whose caller keeps the old value after a tap or a drag goes back to
//! that value: the screen draws what it drew before.

use std::rc::Rc;

use cranpose_liquid::prelude::*;
use cranpose_render_common::scene_store::{ItemRef, LayerRef};
use cranpose_ui::{Box, BoxSpec, Modifier, Point, execute_draw_commands};

use crate::reader::{FRAME_NANOS, Robot, boxes, liquid_screen, slide, tap};

// What the screen draws, and where its layers stand to a hundredth of a point.
#[derive(PartialEq, Debug)]
struct Drawn {
    primitives: Vec<String>,
    layers: Vec<String>,
}

fn drawn(robot: &mut Robot) -> Drawn {
    fn places(layer: LayerRef<'_>, all: &mut Vec<String>) {
        let at = |x, y| {
            let point = layer.transform_to_parent().map_point(Point::new(x, y));
            ((point.x * 100.0).round(), (point.y * 100.0).round())
        };
        all.push(format!("{:?} {:?}", at(0.0, 0.0), at(100.0, 100.0)));
        for item in layer.items() {
            if let ItemRef::Layer(inner) | ItemRef::Leaf(inner) = item {
                places(inner, all);
            }
        }
    }
    let primitives = boxes(robot, |node| {
        let commands = node.node_data.modifier_slices().draw_commands();
        execute_draw_commands(commands, node.rect.size())
            .iter()
            .map(|primitive| format!("{primitive:?}"))
            .collect()
    });
    let mut layers = Vec::new();
    let root = robot.shell_mut().scene().root_layer().expect("a scene");
    places(root, &mut layers);
    Drawn { primitives, layers }
}

// A label that was pressed keeps a layer of its own, so there may be more
// layers than before.
fn assert_drawn(robot: &mut Robot, before: &Drawn, when: &str) {
    let mut now = drawn(robot);
    assert_eq!(now.primitives, before.primitives, "{when}");
    for layer in &before.layers {
        let Some(same) = now.layers.iter().position(|now| now == layer) else {
            panic!("{when} no layer stands at {layer}: {:?}", now.layers);
        };
        now.layers.swap_remove(same);
    }
}

// The shape of a moved lens swings out for about three seconds, longer than
// `wait_for_motion` waits.
fn settle(robot: &mut Robot) {
    for _ in 0..180 {
        robot.advance_time(FRAME_NANOS);
    }
    robot.wait_for_motion();
}

fn goes_back(control: impl Fn() + 'static, from: Point, to: Point) {
    let control = Rc::new(control);
    let (mut robot, _) = liquid_screen(move |_| {
        let control = Rc::clone(&control);
        Box(
            Modifier::empty().padding(20.0),
            BoxSpec::default(),
            move || control(),
        );
    });
    settle(&mut robot);
    let before = drawn(&mut robot);
    tap(&mut robot, to.x, to.y);
    settle(&mut robot);
    assert_drawn(&mut robot, &before, "after a tap");
    robot.mouse_move(from.x, from.y);
    robot.mouse_down();
    slide(&mut robot, from, to);
    assert_ne!(drawn(&mut robot), before, "the lens follows the finger");
    robot.mouse_up();
    settle(&mut robot);
    assert_drawn(&mut robot, &before, "after a drag");
}

#[test]
fn a_toggle_goes_back() {
    goes_back(
        || LiquidToggle(Modifier::empty(), false, |_| {}),
        Point::new(40.0, 34.0),
        Point::new(70.0, 34.0),
    );
}

#[test]
fn a_segmented_control_goes_back() {
    goes_back(
        || {
            LiquidSegmentedControl(
                Modifier::empty().width(300.0),
                0,
                |_| {},
                |scope| {
                    scope.segment("All");
                    scope.segment("Unread");
                    scope.segment("Saved");
                },
            );
        },
        Point::new(60.0, 36.0),
        Point::new(270.0, 36.0),
    );
}

#[test]
fn a_slider_goes_back() {
    goes_back(
        || LiquidSlider(Modifier::empty().width(300.0), 0.2, |_| {}),
        Point::new(84.0, 36.0),
        Point::new(250.0, 36.0),
    );
}

#[test]
fn a_tab_bar_goes_back() {
    goes_back(
        || {
            LiquidTabBar(
                Modifier::empty().width(350.0),
                LiquidTabBarSpec::default(),
                0,
                |_| {},
                |tabs| {
                    for label in ["One", "Two", "Three"] {
                        tabs.tab(icons::SEARCH, label);
                    }
                },
            );
        },
        Point::new(70.0, 50.0),
        Point::new(290.0, 50.0),
    );
}
