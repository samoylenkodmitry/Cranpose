// Counterfactual integration tests exercising observable pointer, cursor,
// selection, keyboard and multi-line IME geometry behavior through existing
// public APIs. Each test fails on unmodified main and passes with the fixes.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::{AppShell, PointerSource};
use cranpose_core::{location_key, remember};
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    BasicSecureTextField, BasicTextField, BasicTextFieldDecorated, BasicTextFieldOptions, Box,
    BoxSpec, Column, ColumnSpec, CursorIcon, FocusRequester, Key, KeyEvent, Modifier, Modifiers,
    Point, PointerIcon, Rect, SecureTextFieldOptions, Size, Text, TextFieldLineLimits,
    TextFieldState, TextRange, TextStyle,
    text::{AnnotatedString, measure_text},
    widgets::{DisableSelection, SelectionContainer},
};

use crate::support_text_field::{FocusedField, SHIFT, text_width};

const CTRL: Modifiers = Modifiers {
    ctrl: true,
    ..Modifiers::NONE
};
const CTRL_SHIFT: Modifiers = Modifiers {
    ctrl: true,
    shift: true,
    ..Modifiers::NONE
};

fn field_shell(content: impl FnMut() + 'static) -> AppShell<TestRenderer> {
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        content,
    );
    shell.set_viewport(400.0, 300.0);
    shell.set_buffer_size(400, 300);
    shell.update();
    shell
}

fn hovered_cursor(shell: &mut AppShell<TestRenderer>, x: f32, y: f32) -> PointerIcon {
    shell.set_pointer_source(PointerSource::Mouse);
    // Reset hover to empty background so each target is tested from Default.
    shell.set_cursor(380.0, 280.0);
    let _: Option<PointerIcon> = shell.take_pointer_icon_change();
    shell.set_cursor(x, y);
    shell
        .take_pointer_icon_change()
        .unwrap_or(PointerIcon::DEFAULT)
}

fn handle_target_count(robot: &mut RobotTestRule<TestRenderer>, field_width: f32) -> usize {
    robot
        .shell_mut()
        .scene()
        .hit_targets()
        .iter()
        .filter(|target| target.rect.width < field_width)
        .count()
}

#[test]
fn mouse_click_and_drag_show_no_touch_handles_or_mobile_pill_while_touch_does() {
    let field_rect = Rc::new(Cell::new(Rect::from_size(Size::default())));
    let report = Rc::clone(&field_rect);
    let mut robot = create_headless_robot_test(400, 240, move || {
        let state = remember(|| TextFieldState::new("hello world")).with(|state| *state);
        BasicTextField(
            state,
            Modifier::empty()
                .offset(20.0, 40.0)
                .size(Size::new(240.0, 60.0))
                .report_window_rect(Rc::clone(&report)),
            TextStyle::default(),
        );
    });
    robot.wait_for_idle();
    let rect = field_rect.get();
    let y = rect.y + 8.0;

    // Mouse click and drag across text must never show touch handles or the
    // mobile floating pill menu.
    robot.shell_mut().set_pointer_source(PointerSource::Mouse);
    robot.mouse_move(rect.x + 2.0, y);
    robot.mouse_down();
    robot.mouse_move(rect.x + 80.0, y);
    robot.mouse_up();
    robot.wait_for_motion();

    let editor = robot
        .shell_mut()
        .ime_editor_state()
        .expect("mouse drag focuses the field");
    assert!(
        editor.selection_end > editor.selection_start,
        "mouse drag must select text, got {editor:?}"
    );
    assert_eq!(
        handle_target_count(&mut robot, rect.width),
        0,
        "mouse drag must not render touch selection handles"
    );
    assert!(
        !robot.find_by_text("Copy").exists(),
        "mouse drag must not auto-open the floating mobile menu"
    );

    // Touch tap raises the touch cursor handle; switching back to mouse clears it.
    robot.advance_time(1_000_000_000);
    robot.shell_mut().set_pointer_source(PointerSource::Touch);
    robot.click_at(rect.x + 10.0, y);
    robot.wait_for_motion();
    assert!(
        handle_target_count(&mut robot, rect.width) >= 1,
        "touch tap must show the touch cursor handle"
    );

    robot.advance_time(1_000_000_000);
    robot.shell_mut().set_pointer_source(PointerSource::Mouse);
    robot.click_at(rect.x + 80.0, y);
    robot.wait_for_motion();
    assert_eq!(
        handle_target_count(&mut robot, rect.width),
        0,
        "mouse click after touch must hide touch handles"
    );
}

#[test]
fn editable_and_selectable_text_install_ibeam_cursor_automatically() {
    let mut shell = field_shell(|| {
        Column(Modifier::empty(), ColumnSpec::default(), || {
            let plain = remember(|| TextFieldState::new("plain")).with(|state| *state);
            BasicTextField(
                plain,
                Modifier::empty().size(Size::new(120.0, 30.0)),
                TextStyle::default(),
            );
            let decorated = remember(|| TextFieldState::new("dec")).with(|state| *state);
            BasicTextFieldDecorated(
                decorated,
                Modifier::empty().size(Size::new(120.0, 30.0)),
                BasicTextFieldOptions::default(),
                |scope| {
                    scope.inner_text_field();
                },
            );
            let secret = remember(|| TextFieldState::new("pw")).with(|state| *state);
            BasicSecureTextField(
                secret,
                Modifier::empty().size(Size::new(120.0, 30.0)),
                SecureTextFieldOptions::default(),
            );
            let custom = remember(|| TextFieldState::new("locked")).with(|state| *state);
            BasicTextField(
                custom,
                Modifier::empty()
                    .size(Size::new(120.0, 30.0))
                    .cursor(CursorIcon::NotAllowed),
                TextStyle::default(),
            );
            SelectionContainer(Modifier::empty(), || {
                Column(Modifier::empty(), ColumnSpec::default(), || {
                    Text(
                        "selectable text",
                        Modifier::empty().size(Size::new(120.0, 30.0)),
                        TextStyle::default(),
                    );
                    DisableSelection(|| {
                        Text(
                            "unselectable text",
                            Modifier::empty().size(Size::new(120.0, 30.0)),
                            TextStyle::default(),
                        );
                    });
                });
            });
        });
    });

    let ibeam = PointerIcon::System(CursorIcon::Text);
    assert_eq!(
        hovered_cursor(&mut shell, 20.0, 10.0),
        ibeam,
        "BasicTextField must show I-beam cursor"
    );
    assert_eq!(
        hovered_cursor(&mut shell, 20.0, 40.0),
        ibeam,
        "BasicTextFieldDecorated must show I-beam cursor"
    );
    assert_eq!(
        hovered_cursor(&mut shell, 20.0, 70.0),
        ibeam,
        "BasicSecureTextField must show I-beam cursor"
    );
    assert_eq!(
        hovered_cursor(&mut shell, 20.0, 100.0),
        PointerIcon::System(CursorIcon::NotAllowed),
        "explicit caller cursor must override default I-beam"
    );
    assert_eq!(
        hovered_cursor(&mut shell, 20.0, 130.0),
        ibeam,
        "selectable Text inside SelectionContainer must show I-beam cursor"
    );
    shell.set_cursor(20.0, 160.0);
    assert_eq!(
        shell.take_pointer_icon_change(),
        Some(PointerIcon::DEFAULT),
        "DisableSelection text must revert to default pointer icon"
    );
}

#[test]
fn shift_click_extends_selection_and_preserves_anchor_in_field_and_container() {
    let field_state = Rc::new(Cell::new(None::<TextFieldState>));
    let field_slot = Rc::clone(&field_state);
    let mut shell = field_shell(move || {
        let state = remember(|| TextFieldState::new("alpha beta gamma")).with(|state| *state);
        field_slot.set(Some(state));
        BasicTextField(
            state,
            Modifier::empty().size(Size::new(300.0, 40.0)),
            TextStyle::default(),
        );
    });
    let state = field_state.get().expect("field composed");
    let x_of = |shell: &AppShell<TestRenderer>, prefix: &str| text_width(shell, prefix);

    shell.set_pointer_source(PointerSource::Mouse);
    shell.set_modifiers(Modifiers::NONE);
    let x_alpha = x_of(&shell, "alpha");
    let x_beta = x_of(&shell, "alpha beta");
    let x_start = x_of(&shell, "al");

    shell.set_cursor(x_alpha, 10.0);
    shell.pointer_pressed();
    shell.pointer_released();
    assert_eq!(
        state.selection(),
        TextRange::new(5, 5),
        "plain click sets anchor at offset 5"
    );

    shell.set_modifiers(SHIFT);
    shell.set_cursor(x_beta, 10.0);
    shell.pointer_pressed();
    shell.pointer_released();
    assert_eq!(
        state.selection(),
        TextRange::new(5, 10),
        "first Shift+Click extends forward from anchor 5"
    );

    shell.set_cursor(x_start, 10.0);
    shell.pointer_pressed();
    shell.pointer_released();
    assert_eq!(
        state.selection(),
        TextRange::new(5, 2),
        "repeated Shift+Click preserves anchor 5 when clicking before it"
    );

    // SelectionContainer Shift+Click across two Text nodes.
    let mut container = field_shell(|| {
        SelectionContainer(Modifier::empty(), || {
            Column(Modifier::empty(), ColumnSpec::default(), || {
                Text("first line", Modifier::empty(), TextStyle::default());
                Text("second line", Modifier::empty(), TextStyle::default());
            });
        });
    });
    let line_height = container
        .app_context()
        .enter(|| measure_text(&AnnotatedString::from("first line"), &TextStyle::default()).height);
    let x_five = text_width(&container, "first");
    let x_three = text_width(&container, "sec");
    let x_two = text_width(&container, "fi");

    container.set_pointer_source(PointerSource::Mouse);
    container.set_modifiers(Modifiers::NONE);
    container.set_cursor(x_five, 4.0);
    container.pointer_pressed();
    container.pointer_released();

    container.set_modifiers(SHIFT);
    container.set_cursor(x_three, line_height + 4.0);
    container.pointer_pressed();
    container.pointer_released();
    container.on_key_event(&KeyEvent::key_down_with_modifiers(
        Key::C,
        "c",
        Modifiers::COMMAND,
    ));
    let copied = container
        .app_context()
        .enter(cranpose_ui::clipboard_session::clipboard_read_text);
    assert_eq!(
        copied.as_deref(),
        Some(" line\nsec"),
        "Shift+Click in SelectionContainer selects from the prior click anchor across texts"
    );

    container.set_cursor(x_two, 4.0);
    container.pointer_pressed();
    container.pointer_released();
    container.on_key_event(&KeyEvent::key_down_with_modifiers(
        Key::C,
        "c",
        Modifiers::COMMAND,
    ));
    let copied_backward = container
        .app_context()
        .enter(cranpose_ui::clipboard_session::clipboard_read_text);
    assert_eq!(
        copied_backward.as_deref(),
        Some("rst"),
        "repeated Shift+Click in SelectionContainer keeps the original anchor"
    );
}

#[test]
fn shift_home_end_word_selection_word_delete_and_page_keys_work() {
    let mut field = FocusedField::new(
        "alpha beta\ngamma delta\nepsilon zeta",
        BasicTextFieldOptions {
            line_limits: TextFieldLineLimits::MultiLine {
                min_lines: 1,
                max_lines: 10,
            },
            ..BasicTextFieldOptions::default()
        },
    );

    // Move to document start, then Shift+End selects the first visual line.
    field.press(Key::MoveHome, CTRL);
    assert_eq!(
        field.selection(),
        (0, 0),
        "Ctrl+Home goes to document start"
    );

    field.press(Key::MoveEnd, SHIFT);
    assert_eq!(
        field.selection(),
        (0, 10),
        "Shift+End selects to the end of the first line"
    );

    // Shift+Home from middle of line 2 selects to line 2 start.
    field.state().set_selection(TextRange::cursor(17));
    field.press(Key::MoveHome, SHIFT);
    assert_eq!(
        field.selection(),
        (11, 17),
        "Shift+Home extends selection to line start"
    );

    // Ctrl+Shift+End extends to document end; Ctrl+Shift+Home extends to start.
    field.state().set_selection(TextRange::cursor(11));
    field.press(Key::MoveEnd, CTRL_SHIFT);
    assert_eq!(
        field.selection(),
        (11, field.text().len()),
        "Ctrl+Shift+End selects to document end"
    );
    field.press(Key::MoveHome, CTRL_SHIFT);
    assert_eq!(
        field.selection(),
        (0, 11),
        "Ctrl+Shift+Home preserves anchor 11 and extends to document start"
    );

    // PageDown and Shift+PageUp navigate multiline fields.
    field.state().set_selection(TextRange::cursor(0));
    field.press(Key::PageDown, Modifiers::NONE);
    assert!(
        field.selection().0 >= 23,
        "PageDown moves toward the last line, got {:?}",
        field.selection()
    );
    field.press(Key::PageUp, SHIFT);
    assert!(
        field.selection().1 > field.selection().0,
        "Shift+PageUp extends selection upward, got {:?}",
        field.selection()
    );

    // Standard Ctrl+Shift+Left/Right word selection and Ctrl+Backspace/Delete.
    if cfg!(not(target_vendor = "apple")) {
        field.state().set_selection(TextRange::cursor(0));
        field.press(Key::DirectionRight, CTRL_SHIFT);
        assert_eq!(
            field.selection(),
            (0, 5),
            "Ctrl+Shift+Right selects one word forward"
        );
        field.press(Key::DirectionRight, CTRL_SHIFT);
        assert_eq!(
            field.selection(),
            (0, 10),
            "second Ctrl+Shift+Right extends to second word"
        );
        field.press(Key::DirectionLeft, CTRL_SHIFT);
        assert_eq!(
            field.selection(),
            (0, 6),
            "Ctrl+Shift+Left shrinks selection by one word"
        );

        field.state().set_selection(TextRange::cursor(10));
        field.press(Key::Backspace, CTRL);
        assert!(
            field.text().starts_with("alpha \n"),
            "Ctrl+Backspace deletes word backward, got {:?}",
            field.text()
        );
        field.state().set_selection(TextRange::cursor(0));
        field.press(Key::Delete, CTRL);
        assert!(
            field.text().starts_with(" \n"),
            "Ctrl+Delete deletes word forward, got {:?}",
            field.text()
        );
    }
}

#[test]
fn context_menu_key_opens_fallback_menu_and_escape_or_typing_dismisses_it() {
    let focus = FocusRequester::new();
    let content_focus = focus.clone();
    let mut robot = create_headless_robot_test(400, 240, move || {
        let state = remember(|| TextFieldState::new("hello world")).with(|state| *state);
        BasicTextField(
            state,
            Modifier::empty()
                .offset(40.0, 80.0)
                .size(Size::new(220.0, 40.0))
                .focus_requester(&content_focus),
            TextStyle::default(),
        );
    });
    robot.wait_for_idle();
    focus.request_focus().expect("focus field");
    robot.wait_for_idle();

    // Key::Menu opens the fallback context menu.
    assert!(
        robot
            .shell_mut()
            .on_key_event(&KeyEvent::key_down(Key::Menu, "")),
        "Key::Menu must be consumed by focused text field"
    );
    robot.wait_for_motion();
    assert!(
        robot.find_by_text("Select all").exists(),
        "Key::Menu must open fallback context menu"
    );

    // Escape dismisses the open menu.
    assert!(
        robot
            .shell_mut()
            .on_key_event(&KeyEvent::key_down(Key::Escape, "")),
        "Escape must dismiss open context menu"
    );
    robot.wait_for_motion();
    assert!(
        !robot.find_by_text("Select all").exists(),
        "Escape must close fallback context menu"
    );

    // Shift+F10 opens the fallback context menu, and typing dismisses it.
    assert!(
        robot
            .shell_mut()
            .on_key_event(&KeyEvent::key_down_with_modifiers(Key::F10, "", SHIFT)),
        "Shift+F10 must open fallback context menu"
    );
    robot.wait_for_motion();
    assert!(
        robot.find_by_text("Select all").exists(),
        "Shift+F10 must open fallback context menu"
    );

    assert!(
        robot
            .shell_mut()
            .on_key_event(&KeyEvent::key_down(Key::A, "a")),
        "typing while context menu is open inserts text"
    );
    robot.wait_for_motion();
    assert!(
        !robot.find_by_text("Select all").exists(),
        "typing must dismiss open context menu"
    );
}

#[test]
fn multiline_text_field_exposes_ime_caret_geometry_across_lines() {
    let mut field = FocusedField::new(
        "ab\ncd",
        BasicTextFieldOptions {
            line_limits: TextFieldLineLimits::MultiLine {
                min_lines: 1,
                max_lines: 4,
            },
            ..BasicTextFieldOptions::default()
        },
    );
    field.shell.update();

    let geom = field
        .shell
        .ime_caret_geometry()
        .expect("multi-line field must expose ImeCaretGeometry");
    let first_line = geom.caret_rect(0);
    let second_line = geom.caret_rect(3);
    assert!(
        second_line.y > first_line.y,
        "caret on line 2 ({}) must lie below line 1 ({})",
        second_line.y,
        first_line.y
    );
    let full = geom.range_rect(0, 5);
    assert!(
        full.height > first_line.height,
        "multi-line range_rect must cover both lines, got {full:?}"
    );
    let hit = geom.closest_character(Point::new(second_line.x + 1.0, second_line.y + 4.0));
    assert_eq!(
        hit,
        Some(3),
        "closest_character on line 2 must hit char 3, not line 1"
    );
}

#[test]
fn selection_container_touch_long_press_raises_start_and_end_handles() {
    let mut robot = create_headless_robot_test(400, 240, || {
        Box(
            Modifier::empty().fill_max_size(),
            BoxSpec::default(),
            || {
                SelectionContainer(Modifier::empty().offset(20.0, 60.0), || {
                    Text("alpha beta gamma", Modifier::empty(), TextStyle::default());
                });
            },
        );
    });
    robot.wait_for_idle();
    let baseline = robot.shell_mut().scene().hit_targets().len();

    robot.shell_mut().set_pointer_source(PointerSource::Touch);
    robot.mouse_move(30.0, 66.0);
    robot.mouse_down();
    for _ in 0..40 {
        robot.advance_time(16_000_000);
    }
    robot.mouse_up();
    robot.wait_for_motion();

    let after = robot.shell_mut().scene().hit_targets().len();
    assert!(
        after >= baseline + 2,
        "touch selection in SelectionContainer must add start and end handles (before={baseline}, after={after})"
    );
    assert!(
        robot.find_by_text("Copy").exists(),
        "touch selection in SelectionContainer opens the floating menu"
    );
}
