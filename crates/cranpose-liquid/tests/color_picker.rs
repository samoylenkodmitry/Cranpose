use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_liquid::prelude::*;
use cranpose_testing::{
    PlacedSemanticsNode, create_headless_robot_test, robot_assertions::find_semantics_node,
};
use cranpose_ui::{Color, Key, KeyEvent, Modifier, Point};

use crate::reader::{
    Robot, is_about, long_press_action, middle, node, nodes, slide, tap, tap_node,
};

#[derive(Clone, Copy)]
struct Screen {
    color: MutableState<Color>,
    open: MutableState<bool>,
    picker: LiquidColorPickerState,
}

// A color well over its open picker, which holds `color`.
fn screen(color: Color, spec: LiquidColorPickerSpec) -> (Robot, Screen) {
    let slot: Rc<Cell<Option<Screen>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let mut robot = create_headless_robot_test(402, 874, move || {
        let (captured, spec) = (Rc::clone(&captured), spec.clone());
        LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
            let color = rememberMutableStateOf(move || color);
            let open = rememberMutableStateOf(|| false);
            let picker = rememberLiquidColorPickerState();
            captured.set(Some(Screen {
                color,
                open,
                picker,
            }));
            LiquidColorWell(Modifier::empty(), "Card color", color.get(), move || {
                open.set(true);
            });
            if open.get() {
                LiquidColorPickerSheet(
                    picker,
                    color.get(),
                    spec,
                    move |next| color.set(next),
                    move || open.set(false),
                );
            }
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    tap_node(&mut robot, "Card color");
    robot.wait_for_motion();
    (robot, slot.get().expect("the composition made the screen"))
}

// A color at the nearest levels of 0 to 255.
fn levels(color: Color) -> Color {
    let [r, g, b, a] =
        [color.r(), color.g(), color.b(), color.a()].map(|share| (share * 255.0).round() / 255.0);
    Color::rgba(r, g, b, a)
}

// The nodes named `label`: the slider, then the field beside it.
fn named(robot: &mut Robot, label: &str) -> Vec<PlacedSemanticsNode> {
    nodes(robot)
        .into_iter()
        .filter(|node| node.label.as_deref() == Some(label))
        .collect()
}

fn slider(robot: &mut Robot, label: &str) -> PlacedSemanticsNode {
    named(robot, label)
        .into_iter()
        .find(|node| !node.editable_text)
        .unwrap_or_else(|| panic!("no slider named {label}"))
}

fn field(robot: &mut Robot, label: &str) -> PlacedSemanticsNode {
    named(robot, label)
        .into_iter()
        .find(|node| node.editable_text)
        .unwrap_or_else(|| panic!("no field named {label}"))
}

// The grid or the spectrum, whose state is the picked color.
fn plane(robot: &mut Robot) -> PlacedSemanticsNode {
    named(robot, "Color")
        .into_iter()
        .find(|node| node.state_description.is_some())
        .expect("the plane of the page")
}

// The point at a share of the width and the height of a node.
fn place(node: &PlacedSemanticsNode, x: f32, y: f32) -> Point {
    let bounds = node.target_bounds();
    Point::new(bounds.x + bounds.width * x, bounds.y + bounds.height * y)
}

fn key(robot: &mut Robot, key: Key, text: &str) {
    robot
        .shell_mut()
        .on_key_event(&KeyEvent::key_down(key, text));
    robot.shell_mut().on_key_event(&KeyEvent::key_up(key));
    robot.wait_for_idle();
}

// Replaces the text of the field named `label`.
fn retype(robot: &mut Robot, label: &str, keys: &[(Key, &str)]) {
    let at = place(&field(robot, label), 0.9, 0.5);
    tap(robot, at.x, at.y);
    for _ in 0..6 {
        key(robot, Key::Backspace, "");
        key(robot, Key::Delete, "");
    }
    for &(code, text) in keys {
        key(robot, code, text);
    }
}

#[test]
fn a_cell_of_the_grid_gives_its_color_and_keeps_the_opacity() {
    let (mut robot, screen) = screen(
        Color::BLACK.with_alpha(0.5),
        LiquidColorPickerSpec::default(),
    );
    let grid = plane(&mut robot);
    // The eighth column of the sixth row, native's orange.
    let at = place(&grid, 7.5 / 12.0, 5.5 / 10.0);
    tap(&mut robot, at.x, at.y);
    assert_eq!(
        levels(screen.color.get()),
        Color::from_rgba_u8(255, 171, 1, 128)
    );
    let corner = place(&grid, 0.999, 0.001);
    robot.mouse_move(at.x, at.y);
    robot.mouse_down();
    slide(&mut robot, at, corner);
    robot.mouse_up();
    robot.wait_for_idle();
    assert_eq!(
        levels(screen.color.get()),
        Color::from_rgba_u8(0, 0, 0, 128),
        "a drag goes on to the cell under the finger"
    );
    assert!(screen.open.get(), "a drag over the grid leaves the sheet");
}

#[test]
fn the_spectrum_runs_from_white_over_the_hue_to_black() {
    let (mut robot, screen) = screen(Color::BLACK, LiquidColorPickerSpec::default());
    tap_node(&mut robot, "Spectrum");
    let spectrum = plane(&mut robot);
    for (x, y, expected) in [
        (0.5, 1.0 / 3.0, Color::from_rgb_u8(0, 255, 0)),
        (0.5, 0.5, Color::from_rgb_u8(0, 255, 255)),
        (0.0, 0.5, Color::WHITE),
        (1.0, 0.5, Color::BLACK),
    ] {
        let at = place(&spectrum, x, y);
        // The last pixel of the plane is the last of the pointer's.
        tap(&mut robot, at.x - x * 0.01, at.y);
        let picked = levels(screen.color.get());
        // One level off at most.
        let near = [
            picked.r() - expected.r(),
            picked.g() - expected.g(),
            picked.b() - expected.b(),
        ]
        .iter()
        .all(|off| off.abs() < 1.5 / 255.0);
        assert!(near, "{picked:?} at {x}, {y} in place of {expected:?}");
    }
}

#[test]
fn a_ring_moves_only_when_the_finger_takes_it() {
    let (mut robot, screen) = screen(Color::rgb(0.0, 0.6, 0.0), LiquidColorPickerSpec::default());
    tap_node(&mut robot, "Sliders");
    let red = slider(&mut robot, "Red");
    let beside = place(&red, 0.6, 0.5);
    tap(&mut robot, beside.x, beside.y);
    assert_eq!(
        levels(screen.color.get()),
        Color::from_rgba_u8(0, 153, 0, 255),
        "a tap on the track leaves the value, as native's does"
    );
    let (ring, end) = (place(&red, 0.05, 0.5), place(&red, 1.2, 0.5));
    robot.mouse_move(ring.x, ring.y);
    robot.mouse_down();
    slide(&mut robot, ring, end);
    robot.mouse_up();
    robot.wait_for_idle();
    assert_eq!(
        levels(screen.color.get()),
        Color::from_rgba_u8(255, 153, 0, 255)
    );
}

#[test]
fn a_typed_number_or_hex_code_is_the_color() {
    let (mut robot, screen) = screen(Color::rgb(0.0, 0.6, 0.0), LiquidColorPickerSpec::default());
    tap_node(&mut robot, "Sliders");
    retype(
        &mut robot,
        "Red",
        &[(Key::Three, "3"), (Key::X, "x"), (Key::Zero, "0")],
    );
    assert_eq!(
        levels(screen.color.get()),
        Color::from_rgba_u8(30, 153, 0, 255),
        "a letter is no digit of a level"
    );
    retype(
        &mut robot,
        "sRGB Hex Color #",
        &[
            (Key::F, "f"),
            (Key::F, "f"),
            (Key::Zero, "0"),
            (Key::Zero, "0"),
            (Key::A, "a"),
        ],
    );
    assert_eq!(
        levels(screen.color.get()),
        Color::from_rgba_u8(30, 153, 0, 255),
        "five digits are no color yet"
    );
    key(&mut robot, Key::A, "a");
    assert_eq!(
        levels(screen.color.get()),
        Color::from_rgba_u8(255, 0, 170, 255)
    );
    assert!(robot.find_by_text("FF00AA").exists());
    assert!(
        robot.find_by_text("170").exists(),
        "the blue field follows the code"
    );
    retype(&mut robot, "Opacity", &[(Key::Four, "4"), (Key::Zero, "0")]);
    assert_eq!(
        levels(screen.color.get()),
        Color::from_rgba_u8(255, 0, 170, 102)
    );
}

#[test]
fn a_field_left_empty_shows_its_value_again() {
    let (mut robot, screen) = screen(Color::rgb(0.0, 0.6, 0.0), LiquidColorPickerSpec::default());
    tap_node(&mut robot, "Sliders");
    retype(&mut robot, "sRGB Hex Color #", &[]);
    assert_eq!(
        levels(screen.color.get()),
        Color::from_rgba_u8(0, 153, 0, 255)
    );
    assert!(!robot.find_by_text("009900").exists());
    let blue = place(&field(&mut robot, "Blue"), 0.5, 0.5);
    tap(&mut robot, blue.x, blue.y);
    assert!(robot.find_by_text("009900").exists());
}

#[test]
fn a_reader_sets_a_slider() {
    let (mut robot, screen) = screen(Color::BLACK, LiquidColorPickerSpec::default());
    let state = |robot: &mut Robot| slider(robot, "Opacity").state_description;
    assert_eq!(state(&mut robot).as_deref(), Some("100%"));
    let tree = robot.shell_mut().semantics_tree().expect("semantics");
    let set = find_semantics_node(tree.root(), &|node| {
        node.description.as_deref() == Some("Opacity") && node.details().set_progress.is_some()
    })
    .and_then(|node| node.details().set_progress.clone())
    .expect("a slider that readers set");
    assert!(set.invoke(0.25));
    robot.wait_for_idle();
    assert_eq!(state(&mut robot).as_deref(), Some("25%"));
    assert_eq!(levels(screen.color.get()), Color::from_rgba_u8(0, 0, 0, 64));
}

#[test]
fn swatches_add_pick_and_delete_a_color() {
    let (mut robot, screen) = screen(Color::rgb(0.0, 0.6, 0.0), LiquidColorPickerSpec::default());
    assert_eq!(screen.picker.swatches().len(), 5);
    tap_node(&mut robot, "Add color to swatches");
    tap_node(&mut robot, "Add color to swatches");
    assert_eq!(
        screen.picker.swatches().len(),
        6,
        "a color stands in the swatches once"
    );
    assert_eq!(node(&mut robot, "#009900").selected, Some(true));
    tap_node(&mut robot, "#FF3A30");
    assert_eq!(
        levels(screen.color.get()),
        Color::from_rgba_u8(255, 58, 48, 255)
    );
    assert_eq!(node(&mut robot, "#009900").selected, Some(false));
    long_press_action(&mut robot, "Delete").invoke();
    robot.wait_for_motion();
    tap_node(&mut robot, "Delete");
    robot.wait_for_motion();
    assert_eq!(
        screen.picker.swatches().len(),
        5,
        "the first swatch left the row"
    );
    assert_ne!(
        levels(screen.picker.swatches()[0]),
        Color::from_rgba_u8(0, 0, 0, 255)
    );
}

// The spectrum gives many colors for one hex code.
#[test]
fn colors_with_one_hex_code_are_one_swatch() {
    let (mut robot, screen) = screen(Color::BLACK, LiquidColorPickerSpec::default());
    tap_node(&mut robot, "Spectrum");
    let spectrum = plane(&mut robot);
    let mut picked = Vec::new();
    for x in [0.5, 0.5002] {
        let at = place(&spectrum, x, 0.4);
        tap(&mut robot, at.x, at.y);
        picked.push(screen.color.get());
        tap_node(&mut robot, "Add color to swatches");
    }
    assert_ne!(picked[0], picked[1]);
    assert_eq!(levels(picked[0]), levels(picked[1]));
    assert_eq!(screen.picker.swatches().len(), 6);

    screen.picker.set_swatches(picked.iter().copied());
    robot.wait_for_idle();
    assert_eq!(screen.picker.swatches(), picked[..1]);
}

#[test]
fn the_swatches_leave_a_margin_below_them() {
    let (mut robot, _) = screen(Color::BLACK, LiquidColorPickerSpec::default());
    let swatches = node(&mut robot, "#000000").layout_bounds;
    // The sheet floats 8 points from the sides and the end of the window, so
    // it is drawn that much smaller. The color beside the swatches is 78 points
    // high.
    let scale = (402.0 - 2.0 * 8.0) / 402.0;
    assert!(
        is_about((874.0 - 8.0 - swatches.y) / scale, 78.0 + 16.0),
        "{swatches:?}"
    );
}

#[test]
fn the_controls_scroll_in_a_low_window() {
    let (mut robot, screen) = screen(Color::rgb(0.0, 0.6, 0.0), LiquidColorPickerSpec::default());
    robot.set_viewport(402, 400);
    robot.wait_for_motion();
    // The grid takes a finger for itself, so this one drags beside it.
    let (low, high) = (Point::new(8.0, 380.0), Point::new(8.0, 40.0));
    robot.mouse_move(low.x, low.y);
    robot.mouse_down();
    slide(&mut robot, low, high);
    robot.mouse_up();
    robot.wait_for_motion();
    tap_node(&mut robot, "Add color to swatches");
    assert_eq!(screen.picker.swatches().len(), 6);
    assert_eq!(levels(screen.color.get()), Color::from_rgb_u8(0, 153, 0));
}

#[test]
fn close_slides_the_sheet_out_and_dismisses_it() {
    let (mut robot, screen) = screen(Color::BLACK, LiquidColorPickerSpec::default());
    let close = middle(&mut robot, "Close");
    tap(&mut robot, close.x, close.y);
    robot.wait_for_motion();
    assert!(!screen.open.get());
}

#[test]
fn an_app_names_the_picker_and_leaves_the_opacity_out() {
    let (mut robot, _) = screen(
        Color::BLACK,
        LiquidColorPickerSpec {
            title: Some("Card".to_owned()),
            supports_opacity: false,
        },
    );
    assert!(robot.find_by_text("Card").exists());
    assert!(!robot.find_by_text("Color").exists());
    assert!(named(&mut robot, "Opacity").is_empty());
}
