// What the platform reader sees of a headless robot's screen, and what the
// screen lays out and draws.

use std::{cell::RefCell, rc::Rc};

use cranpose_liquid::prelude::{LiquidTheme, LiquidThemeSpec, SchemeMode};
use cranpose_render_common::scene_store::{ItemRef, LayerRef};
use cranpose_testing::{
    PlacedSemanticsNode, RobotTestRule, TestRenderer, create_headless_robot_test,
    placed_semantics_from_shell, robot_assertions::find_semantics_node,
};
use cranpose_ui::{
    LayoutBox, Point, SemanticsCustomAction, SemanticsLongClick, SemanticsNode,
    execute_draw_commands,
};
use cranpose_ui_graphics::{Brush, Color, DrawPrimitive, ProjectiveTransform, Rect};

pub(crate) type Robot = RobotTestRule<TestRenderer>;

pub(crate) const FRAME_NANOS: u64 = 16_666_667;

// What a screen's taps ran, in order.
pub(crate) type Log = Rc<RefCell<Vec<&'static str>>>;

// A 400 by 800 window that shows `content` in the light Liquid theme, with
// the reader tree on. `content` gets the log its taps write to.
pub(crate) fn liquid_screen(content: impl Fn(&Log) + 'static) -> (Robot, Log) {
    let log: Log = Rc::default();
    let record = Rc::clone(&log);
    let content = Rc::new(content);
    let mut robot = create_headless_robot_test(400, 800, move || {
        let (record, content) = (Rc::clone(&record), Rc::clone(&content));
        LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
            content(&record);
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    (robot, log)
}

// The reader nodes that are not hidden.
pub(crate) fn nodes(robot: &mut Robot) -> Vec<PlacedSemanticsNode> {
    let tree = placed_semantics_from_shell(robot.shell_mut()).expect("placed controls");
    tree.flatten()
        .into_iter()
        .filter(|node| !node.hidden)
        .cloned()
        .collect()
}

// The reader node named `label`.
pub(crate) fn node(robot: &mut Robot, label: &str) -> PlacedSemanticsNode {
    nodes(robot)
        .into_iter()
        .find(|node| node.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("no reader node named {label}"))
}

// A press and release at (`x`, `y`), then the frames it starts.
pub(crate) fn tap(robot: &mut Robot, x: f32, y: f32) {
    robot.mouse_move(x, y);
    robot.mouse_down();
    robot.mouse_up();
    robot.wait_for_idle();
}

// A tap at the middle of where the reader node named `label` shows.
pub(crate) fn tap_node(robot: &mut Robot, label: &str) {
    let place = middle(robot, label);
    tap(robot, place.x, place.y);
}

// The custom action named `label` that a node of the screen offers a reader.
pub(crate) fn custom_action(robot: &mut Robot, label: &str) -> SemanticsCustomAction {
    let named = |node: &SemanticsNode| {
        node.details()
            .custom_actions
            .iter()
            .find(|action| action.label == label)
            .cloned()
    };
    let tree = robot.shell_mut().semantics_tree().expect("semantics");
    find_semantics_node(tree.root(), &|node| named(node).is_some())
        .and_then(named)
        .unwrap_or_else(|| panic!("no node offers a {label} action"))
}

// Holds the pointer down on (`x`, `y`) for `millis`, in frames of 50 ms.
pub(crate) fn hold(robot: &mut Robot, x: f32, y: f32, millis: u64) {
    robot.mouse_move(x, y);
    robot.mouse_down();
    for _ in 0..millis / 50 {
        robot.advance_time(50_000_000);
    }
}

// Moves the held pointer from `from` to `to` over ten frames.
pub(crate) fn slide(robot: &mut Robot, from: Point, to: Point) {
    for step in 1..=10 {
        let part = step as f32 / 10.0;
        robot.advance_time(FRAME_NANOS);
        robot.mouse_move(
            from.x + (to.x - from.x) * part,
            from.y + (to.y - from.y) * part,
        );
    }
}

// The middle of where the reader node named `label` shows.
pub(crate) fn middle(robot: &mut Robot, label: &str) -> Point {
    let bounds = node(robot, label).target_bounds();
    Point::new(
        bounds.x + bounds.width * 0.5,
        bounds.y + bounds.height * 0.5,
    )
}

// The long press that a node of the screen offers a reader under `label`.
pub(crate) fn long_press_action(robot: &mut Robot, label: &str) -> SemanticsLongClick {
    let tree = robot.shell_mut().semantics_tree().expect("semantics");
    find_semantics_node(tree.root(), &|node| {
        node.details().on_long_click_label.as_deref() == Some(label)
    })
    .and_then(|node| node.details().on_long_click.clone())
    .unwrap_or_else(|| panic!("no node offers a {label} long press"))
}

// Every laid out box of the screen, a parent before its children.
pub(crate) fn boxes<T>(robot: &mut Robot, mut found: impl FnMut(&LayoutBox) -> Vec<T>) -> Vec<T> {
    fn visit<T>(node: &LayoutBox, found: &mut dyn FnMut(&LayoutBox) -> Vec<T>, all: &mut Vec<T>) {
        all.extend(found(node));
        for child in &node.children {
            visit(child, found, all);
        }
    }
    robot.shell_mut().with_layout_tree(|tree| {
        let mut all = Vec::new();
        visit(
            tree.expect("a laid out screen").root(),
            &mut found,
            &mut all,
        );
        all
    })
}

// The filled round rectangles over `at` in the window with their colors, from
// the bottom to the top.
pub(crate) fn capsules_at(robot: &mut Robot, at: Point) -> Vec<(Rect, Color)> {
    boxes(robot, |node| {
        let commands = node.node_data.modifier_slices().draw_commands();
        execute_draw_commands(commands, node.rect.size())
            .into_iter()
            .filter_map(|primitive| match primitive {
                DrawPrimitive::RoundRect {
                    rect,
                    brush: Brush::Solid(color),
                    stroke: None,
                    ..
                } => Some((rect.translate(node.rect.x, node.rect.y), color)),
                _ => None,
            })
            .filter(|(rect, _)| rect.contains(at.x, at.y))
            .collect()
    })
}

// What the layers over a text make of it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LayersOver {
    pub(crate) opacity: f32,
    pub(crate) scale: f32,
    pub(crate) to_window: ProjectiveTransform,
}

// The layers over the text `label` as the screen draws it, `None` when it is
// not there.
pub(crate) fn layers_over(robot: &mut Robot, label: &str) -> Option<LayersOver> {
    fn within(layer: LayerRef<'_>, label: &str) -> Option<LayersOver> {
        layer.items().find_map(|item| match item {
            ItemRef::Text(text) if text.render_text.text() == label => Some(LayersOver {
                opacity: 1.0,
                scale: 1.0,
                to_window: ProjectiveTransform::identity(),
            }),
            ItemRef::Layer(layer) | ItemRef::Leaf(layer) => {
                within(layer, label).map(|over| LayersOver {
                    opacity: over.opacity * layer.opacity(),
                    scale: over.scale * layer.graphics_layer().scale,
                    to_window: over.to_window.then(layer.transform_to_parent()),
                })
            }
            _ => None,
        })
    }
    let root = robot.shell_mut().scene().root_layer().expect("a scene");
    within(root, label)
}

// The share of its way that a spring has gone after `seconds`. `response` is the
// time of a full turn without damping.
pub(crate) fn spring_share(damping: f32, response: f32, seconds: f32) -> f32 {
    let speed = std::f32::consts::TAU / response * seconds;
    if damping >= 1.0 {
        return 1.0 - (1.0 + speed) * (-speed).exp();
    }
    let slowed = (1.0 - damping * damping).sqrt();
    let swing = speed * slowed;
    1.0 - (-damping * speed).exp() * (swing.cos() + damping / slowed * swing.sin())
}

pub(crate) fn is_about(length: f32, expected: f32) -> bool {
    (length - expected).abs() < 0.01
}

// The rectangles `thickness` points tall that the screen draws, in window
// points.
pub(crate) fn lines(robot: &mut Robot, thickness: f32) -> Vec<Rect> {
    boxes(robot, |node| {
        let commands = node.node_data.modifier_slices().draw_commands();
        execute_draw_commands(commands, node.rect.size())
            .into_iter()
            .filter_map(|primitive| match primitive {
                DrawPrimitive::Rect { rect, .. } if is_about(rect.height, thickness) => {
                    Some(Rect {
                        x: node.rect.x + rect.x,
                        y: node.rect.y + rect.y,
                        ..rect
                    })
                }
                _ => None,
            })
            .collect()
    })
}
