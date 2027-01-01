// `LiquidTextEditor` and the caret of `LiquidTextField` through the headless
// robot.

use std::{cell::Cell, rc::Rc};

use cranpose_foundation::text::TextFieldState;
use cranpose_liquid::prelude::*;
use cranpose_testing::create_headless_robot_test;
use cranpose_ui::{
    Key, KeyEvent, Modifier, Point, PointerSource, Size,
    clipboard_session::clipboard_write_text,
    execute_draw_commands,
    widgets::{Column, ColumnSpec},
};
use cranpose_ui_graphics::{Brush, Color, DrawPrimitive, Rect};

use crate::reader::{Robot, boxes, hold, node, slide, tap};

const EDITOR: Size = Size {
    width: 300.0,
    height: 120.0,
};

// An editor at the top left corner of the window over a one-line field, with
// the state of the editor and the accent color.
fn screen(text: &'static str) -> (Robot, TextFieldState, Color) {
    let slot: Rc<Cell<Option<(TextFieldState, Color)>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let mut robot = create_headless_robot_test(400, 300, move || {
        let captured = Rc::clone(&captured);
        LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
            let note = cranpose_core::remember(|| TextFieldState::new(text)).with(|state| *state);
            let name = cranpose_core::remember(|| TextFieldState::new("")).with(|state| *state);
            captured.set(Some((note, liquid_colors().accent)));
            Column(Modifier::empty(), ColumnSpec::default(), move || {
                LiquidTextEditor(Modifier::empty().size(EDITOR), note, "Note");
                LiquidTextField(Modifier::empty().width(300.0), name, "Name");
            });
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    let (state, accent) = slot.get().expect("the composition remembered the text");
    (robot, state, accent)
}

fn type_key(robot: &mut Robot, key: Key, text: &str) {
    robot
        .shell_mut()
        .on_key_event(&KeyEvent::key_down(key, text));
    robot.shell_mut().on_key_event(&KeyEvent::key_up(key));
    robot.wait_for_motion();
}

// Where the caret of the focused field, in `accent`, stands in the window. The
// caret blinks by the clock of the host, so it starts its light half first.
fn caret(robot: &mut Robot, accent: Color) -> Option<Rect> {
    let app = robot.shell_mut().app_context();
    app.enter(cranpose_ui::reset_cursor_blink);
    boxes(robot, |node| {
        let commands = node.node_data.modifier_slices().draw_commands();
        execute_draw_commands(commands, node.rect.size())
            .into_iter()
            .filter_map(|primitive| match primitive {
                DrawPrimitive::Rect {
                    rect,
                    brush: Brush::Solid(color),
                    ..
                } if color == accent => Some(rect.translate(node.rect.x, node.rect.y)),
                _ => None,
            })
            .collect()
    })
    .pop()
}

#[test]
fn a_tap_under_the_text_of_an_editor_puts_the_caret_at_its_end() {
    let (mut robot, state, accent) = screen("Ada");
    assert_eq!(caret(&mut robot, accent), None);
    let editor = node(&mut robot, "Note");
    assert!(editor.editable_text);
    assert_eq!(editor.layout_bounds.size(), EDITOR);
    tap(&mut robot, 200.0, 110.0);
    robot.wait_for_motion();
    let caret = caret(&mut robot, accent).expect("a caret in the accent color");
    assert!(
        caret.y >= 8.0 && caret.y + caret.height <= 32.0,
        "{caret:?}"
    );
    type_key(&mut robot, Key::B, "!");
    assert_eq!(state.text(), "Ada!");
}

#[test]
fn the_lines_of_an_editor_stand_22_points_apart() {
    let (mut robot, _, accent) = screen("");
    tap(&mut robot, 20.0, 20.0);
    let lines = [(); 3].map(|()| {
        type_key(&mut robot, Key::Enter, "\n");
        caret(&mut robot, accent).expect("a caret").y
    });
    assert!((lines[1] - lines[0] - 22.0).abs() < 0.01, "{lines:?}");
}

#[test]
fn an_editor_scrolls_the_line_of_the_caret_into_view() {
    let (mut robot, state, accent) = screen("");
    tap(&mut robot, 20.0, 20.0);
    for _ in 0..9 {
        type_key(&mut robot, Key::Enter, "\n");
    }
    assert_eq!(state.text().lines().count(), 9);
    let caret = caret(&mut robot, accent).expect("a caret");
    assert!(
        caret.y > 60.0 && caret.y + caret.height <= EDITOR.height,
        "{caret:?}"
    );
}

#[test]
fn a_finger_drags_the_text_of_a_longer_editor() {
    let (mut robot, state, accent) = screen("one\ntwo\nthree\nfour\nfive\nsix\nseven\neight");
    robot.shell_mut().set_pointer_source(PointerSource::Touch);
    tap(&mut robot, 20.0, 20.0);
    robot.wait_for_motion();
    let selection = state.selection();
    let before = caret(&mut robot, accent).expect("a caret").y;

    robot.mouse_move(20.0, 100.0);
    robot.mouse_down();
    slide(&mut robot, Point::new(20.0, 100.0), Point::new(20.0, 40.0));
    robot.mouse_up();
    robot.wait_for_motion();
    let after = caret(&mut robot, accent).expect("a caret").y;
    assert!(
        before - after > 30.0,
        "the caret went from {before} to {after}"
    );
    assert_eq!(state.selection(), selection, "the drag selects nothing");
}

#[test]
fn a_focused_field_shows_a_caret_in_the_accent_color() {
    let (mut robot, _, accent) = screen("");
    tap(&mut robot, 100.0, 137.0);
    robot.wait_for_motion();
    let caret = caret(&mut robot, accent).expect("a caret in the accent color");
    assert!(
        caret.y > 120.0 && caret.y + caret.height < 154.0,
        "{caret:?}"
    );
}

// The targets under `(x, y)` that are smaller than a field, topmost first.
fn small_targets(robot: &mut Robot, x: f32, y: f32) -> Vec<Rect> {
    let targets = robot.shell_mut().scene().hit_targets();
    let rects = targets.iter().rev().map(|target| target.rect);
    rects
        .filter(|rect| rect.contains(x, y) && rect.width < 100.0)
        .collect()
}

fn copy_a_word(robot: &mut Robot) {
    let app = robot.shell_mut().app_context();
    app.enter(|| clipboard_write_text("Grace"));
}

// Whether the menu of the caret is open, after `copy_a_word`.
fn caret_menu(robot: &mut Robot) -> bool {
    robot.find_by_text("Paste").exists()
}

#[test]
fn a_tap_shows_no_handle_and_a_tap_on_the_caret_opens_its_menu() {
    // At the start of the text of the editor and of the field under it.
    for (x, y, line_bottom) in [(6.0, 20.0, 31.0), (8.0, 137.0, 150.0)] {
        let (mut robot, state, accent) = screen("Ada");
        copy_a_word(&mut robot);
        robot.shell_mut().set_pointer_source(PointerSource::Touch);
        tap(&mut robot, x, y);
        robot.wait_for_motion();
        let caret = caret(&mut robot, accent).expect("a caret");
        assert_eq!(
            small_targets(&mut robot, caret.x, line_bottom + 10.0),
            Vec::new(),
            "a handle hangs under the caret at {caret:?}"
        );
        assert!(
            !caret_menu(&mut robot),
            "the first tap only puts the caret there"
        );

        // Later than a double tap.
        robot.advance_time(1_000_000_000);
        tap(&mut robot, x, y);
        robot.wait_for_motion();
        assert!(caret_menu(&mut robot), "a tap on the caret opens the menu");
        robot.advance_time(1_000_000_000);
        tap(&mut robot, x, y);
        robot.wait_for_motion();
        assert!(!caret_menu(&mut robot), "the next tap closes it");
        assert!(state.selection().collapsed());
    }
}

// The empty field of the screen, whose caret can only stand at its start, after
// one tap by `source` in it.
fn focused_empty_field(source: PointerSource) -> Robot {
    let (mut robot, ..) = screen("");
    copy_a_word(&mut robot);
    robot.shell_mut().set_pointer_source(source);
    tap(&mut robot, 8.0, 137.0);
    robot.wait_for_motion();
    robot.advance_time(1_000_000_000);
    robot
}

fn slide_away_and_back(robot: &mut Robot) {
    for y in [127.0, 107.0, 127.0, 137.0] {
        robot.mouse_move(8.0, y);
        robot.wait_for_idle();
    }
    robot.mouse_up();
}

fn cancel(robot: &mut Robot) {
    robot.shell_mut().cancel_gesture();
}

#[test]
fn a_press_that_is_no_tap_opens_no_menu_of_the_caret() {
    for end in [slide_away_and_back, cancel] {
        let mut robot = focused_empty_field(PointerSource::Touch);
        robot.mouse_move(8.0, 137.0);
        robot.mouse_down();
        end(&mut robot);
        robot.wait_for_motion();
        assert!(!caret_menu(&mut robot));
    }
}

#[test]
fn a_finger_that_rests_on_the_caret_opens_its_menu_as_it_lifts() {
    let mut robot = focused_empty_field(PointerSource::Touch);
    hold(&mut robot, 8.0, 137.0, 1_000);
    assert!(!caret_menu(&mut robot));
    robot.mouse_up();
    robot.wait_for_motion();
    assert!(caret_menu(&mut robot));
}

#[test]
fn a_click_on_the_caret_opens_no_menu_for_fingers() {
    let mut robot = focused_empty_field(PointerSource::Mouse);
    tap(&mut robot, 8.0, 137.0);
    robot.wait_for_motion();
    assert!(!caret_menu(&mut robot));
}
