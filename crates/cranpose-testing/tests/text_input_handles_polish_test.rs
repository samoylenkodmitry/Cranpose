// End-to-end integration tests for macOS and cross-platform keyboard editing
// parity, native platform text menu hooks, multi-line/wrapped ImeCaretGeometry,
// grapheme-safe handle clamping, and SelectionContainer touch handles.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::PointerSource;
use cranpose_core::remember;
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    BasicSecureTextField, BasicTextField, BasicTextFieldOptions, Column, ColumnSpec,
    FocusRequester, Key, Modifier, Modifiers, PlatformTextMenuHandler, Point, PointerButton,
    ScrollState, SecureTextFieldOptions, Size, Text, TextEditingPlatform, TextFieldLineLimits,
    TextFieldState, TextMenuAction, TextMenuMutability, TextMenuPrivacy, TextMenuRequest,
    TextRange, TextStyle,
    clipboard_session::{clipboard_read_text, clipboard_write_text},
    text_selection::{
        HANDLE_GRAB_SLOP, HANDLE_RADIUS, HandleKind, selection_after_handle_drag_in_text,
    },
    widgets::SelectionContainer,
};

use crate::support_text_field::{FocusedField, find_end_selection_handle, text_width};

const CMD: Modifiers = Modifiers {
    meta: true,
    ..Modifiers::NONE
};
const CMD_SHIFT: Modifiers = Modifiers {
    meta: true,
    shift: true,
    ..Modifiers::NONE
};
const OPT: Modifiers = Modifiers {
    alt: true,
    ..Modifiers::NONE
};
const OPT_SHIFT: Modifiers = Modifiers {
    alt: true,
    shift: true,
    ..Modifiers::NONE
};
const CTRL: Modifiers = Modifiers {
    ctrl: true,
    ..Modifiers::NONE
};
const CTRL_SHIFT: Modifiers = Modifiers {
    ctrl: true,
    shift: true,
    ..Modifiers::NONE
};

#[derive(Clone, Default)]
struct RecordingMenuHandler {
    claim: Rc<Cell<bool>>,
    requests: Rc<RefCell<Vec<TextMenuRequest>>>,
    dismissals: Rc<Cell<u32>>,
}

impl RecordingMenuHandler {
    fn claiming() -> Self {
        Self {
            claim: Rc::new(Cell::new(true)),
            requests: Rc::new(RefCell::new(Vec::new())),
            dismissals: Rc::new(Cell::new(0)),
        }
    }
}

impl PlatformTextMenuHandler for RecordingMenuHandler {
    fn present_text_menu(&self, request: TextMenuRequest) -> bool {
        self.requests.borrow_mut().push(request);
        self.claim.get()
    }

    fn dismiss_text_menu(&self) {
        self.dismissals.set(self.dismissals.get() + 1);
    }
}

fn right_click(robot: &mut RobotTestRule<TestRenderer>, x: f32, y: f32) {
    robot.shell_mut().set_pointer_source(PointerSource::Mouse);
    robot.mouse_move(x, y);
    robot
        .shell_mut()
        .primary()
        .mouse_button_pressed(PointerButton::Secondary);
    robot
        .shell_mut()
        .primary()
        .mouse_button_released(PointerButton::Secondary);
    robot.wait_for_motion();
}

#[test]
fn macos_navigation_and_selection_shortcuts() {
    let mut field = FocusedField::new(
        "one two three four five six seven eight nine ten eleven twelve\nsecond line\nthird line",
        BasicTextFieldOptions {
            line_limits: TextFieldLineLimits::MultiLine {
                min_lines: 1,
                max_lines: 10,
            },
            ..BasicTextFieldOptions::default()
        },
    );
    field
        .shell
        .set_text_editing_platform(TextEditingPlatform::MacOs);

    // Cmd+Up / Cmd+Down go to document start / end (and with Shift extend).
    field.press(Key::DirectionUp, CMD);
    assert_eq!(field.selection(), (0, 0), "Cmd+Up moves to document start");
    field.press(Key::DirectionDown, CMD_SHIFT);
    assert_eq!(
        field.selection(),
        (0, field.text().len()),
        "Cmd+Shift+Down selects to document end"
    );
    // Plain Left collapses selection to min; plain Right collapses to max.
    field.press(Key::DirectionLeft, Modifiers::NONE);
    assert_eq!(field.selection(), (0, 0), "Left collapses selection to min");
    field.press(Key::DirectionDown, CMD_SHIFT);
    field.press(Key::DirectionRight, Modifiers::NONE);
    assert_eq!(
        field.selection(),
        (field.text().len(), field.text().len()),
        "Right collapses selection to max"
    );

    // Option+Left/Right word navigation and Option+Shift+Left/Right selection.
    field.press(Key::DirectionUp, CMD);
    field.press(Key::DirectionRight, OPT);
    assert_eq!(field.selection(), (3, 3), "Option+Right jumps word forward");
    field.press(Key::DirectionRight, OPT_SHIFT);
    assert_eq!(
        field.selection(),
        (3, 7),
        "Option+Shift+Right extends selection by one word"
    );
    field.press(Key::DirectionLeft, OPT_SHIFT);
    assert_eq!(
        field.selection(),
        (3, 4),
        "Option+Shift+Left reverses while preserving anchor 3"
    );
    field.press(Key::DirectionLeft, OPT_SHIFT);
    assert_eq!(
        field.selection(),
        (0, 3),
        "Option+Shift+Left crosses anchor 3 cleanly"
    );

    // Cmd+Right / Cmd+Left jump to visual wrapped line ends (with Shift).
    field.press(Key::DirectionUp, CMD);
    field.press(Key::DirectionRight, CMD);
    let wrapped_line_end = field.selection().1;
    assert!(
        wrapped_line_end > 0 && wrapped_line_end < 62,
        "Cmd+Right stops at wrapped visual line end ({wrapped_line_end})"
    );
    field.press(Key::DirectionLeft, CMD_SHIFT);
    assert_eq!(
        field.selection(),
        (0, wrapped_line_end),
        "Cmd+Shift+Left selects back to visual line start"
    );

    // Option+Down / Option+Up jump by hard paragraph (and extend with Shift).
    field.press(Key::DirectionUp, CMD);
    field.press(Key::DirectionDown, OPT);
    assert_eq!(
        field.selection(),
        (62, 62),
        "Option+Down moves to end of first paragraph"
    );
    field.press(Key::DirectionDown, OPT_SHIFT);
    assert_eq!(
        field.selection(),
        (62, 74),
        "Option+Shift+Down extends across second paragraph"
    );
    field.press(Key::DirectionUp, OPT);
    assert_eq!(
        field.selection(),
        (0, 0),
        "Option+Up from end of paragraph 1 moves to start of paragraph 1"
    );
}

#[test]
fn macos_cocoa_control_and_deletion_bindings() {
    let mut cocoa = FocusedField::new(
        "hello world\nsecond row",
        BasicTextFieldOptions {
            line_limits: TextFieldLineLimits::MultiLine {
                min_lines: 1,
                max_lines: 5,
            },
            ..BasicTextFieldOptions::default()
        },
    );
    cocoa
        .shell
        .set_text_editing_platform(TextEditingPlatform::MacOs);
    cocoa.state().set_selection(TextRange::cursor(5));
    cocoa.press(Key::A, CTRL);
    assert_eq!(cocoa.selection(), (0, 0), "Ctrl+A moves to line start");
    cocoa.press(Key::F, CTRL_SHIFT);
    assert_eq!(cocoa.selection(), (0, 1), "Ctrl+Shift+F selects char right");
    cocoa.press(Key::E, CTRL_SHIFT);
    assert_eq!(
        cocoa.selection(),
        (0, 11),
        "Ctrl+Shift+E extends to line end"
    );
    cocoa.press(Key::B, CTRL);
    assert_eq!(cocoa.selection(), (0, 0), "Ctrl+B collapses selection left");
    cocoa.press(Key::N, CTRL);
    assert_eq!(cocoa.selection(), (12, 12), "Ctrl+N moves down one line");
    cocoa.press(Key::P, CTRL);
    assert_eq!(cocoa.selection(), (0, 0), "Ctrl+P moves up one line");

    cocoa.press(Key::D, CTRL);
    assert_eq!(
        cocoa.text(),
        "ello world\nsecond row",
        "Ctrl+D deletes character forward"
    );
    cocoa.press(Key::F, CTRL);
    cocoa.press(Key::H, CTRL);
    assert_eq!(
        cocoa.text(),
        "llo world\nsecond row",
        "Ctrl+H deletes character backward"
    );
    cocoa.state().set_selection(TextRange::cursor(3));
    cocoa.press(Key::K, CTRL);
    assert_eq!(
        cocoa.text(),
        "llo\nsecond row",
        "Ctrl+K kills to end of line"
    );
    cocoa.press(Key::K, CTRL);
    assert_eq!(
        cocoa.text(),
        "llosecond row",
        "Ctrl+K at line end kills the newline"
    );

    // macOS Option+Backspace/Delete and Cmd+Backspace/Delete.
    let mut deletions = FocusedField::new("one two three four", BasicTextFieldOptions::default());
    deletions
        .shell
        .set_text_editing_platform(TextEditingPlatform::MacOs);
    deletions.press(Key::Backspace, OPT);
    assert_eq!(
        deletions.text(),
        "one two three ",
        "Option+Backspace deletes word backward"
    );
    deletions.state().set_selection(TextRange::cursor(0));
    deletions.press(Key::Delete, OPT);
    assert_eq!(
        deletions.text(),
        " two three ",
        "Option+Delete deletes word forward"
    );
    deletions.state().set_selection(TextRange::cursor(5));
    deletions.press(Key::Backspace, CMD);
    assert_eq!(
        deletions.text(),
        "three ",
        "Cmd+Backspace deletes to visual line start"
    );
    deletions.state().set_selection(TextRange::cursor(2));
    deletions.press(Key::Delete, CMD);
    assert_eq!(
        deletions.text(),
        "th",
        "Cmd+Delete deletes to visual line end"
    );
}

struct MenuFixture {
    robot: RobotTestRule<TestRenderer>,
    plain: TextFieldState,
    secret: TextFieldState,
    other_focus: FocusRequester,
    handler: RecordingMenuHandler,
}

fn menu_fixture() -> MenuFixture {
    let field_slot = Rc::new(Cell::new(None::<TextFieldState>));
    let secret_slot = Rc::new(Cell::new(None::<TextFieldState>));
    let other_focus = FocusRequester::new();
    let captured_field = Rc::clone(&field_slot);
    let captured_secret = Rc::clone(&secret_slot);
    let captured_focus = other_focus.clone();
    let mut robot = create_headless_robot_test(500, 320, move || {
        let plain = remember(|| TextFieldState::new("alpha beta")).with(|state| *state);
        let secret = remember(|| TextFieldState::new("topsecret")).with(|state| *state);
        captured_field.set(Some(plain));
        captured_secret.set(Some(secret));
        let focus = captured_focus.clone();
        Column(
            Modifier::empty().offset(20.0, 20.0),
            ColumnSpec::default(),
            move || {
                BasicTextField(
                    plain,
                    Modifier::empty().size(Size::new(240.0, 36.0)),
                    TextStyle::default(),
                );
                BasicSecureTextField(
                    secret,
                    Modifier::empty()
                        .size(Size::new(240.0, 36.0))
                        .focus_requester(&focus),
                    SecureTextFieldOptions::default(),
                );
                SelectionContainer(Modifier::empty(), || {
                    Text(
                        "readonly words",
                        Modifier::empty().size(Size::new(240.0, 36.0)),
                        TextStyle::default(),
                    );
                });
            },
        );
    });
    robot.wait_for_idle();
    let handler = RecordingMenuHandler::claiming();
    robot.shell_mut().set_platform_text_menu(handler.clone());
    robot
        .shell_mut()
        .app_context()
        .enter(|| clipboard_write_text("CLIP"));
    MenuFixture {
        robot,
        plain: field_slot.get().expect("plain field"),
        secret: secret_slot.get().expect("secret field"),
        other_focus,
        handler,
    }
}

#[test]
fn platform_text_menu_hook_handles_editable_and_secure_fields() {
    let mut fx = menu_fixture();

    // Right-click inside existing selection on editable field: preserves
    // selection, offers Cut/Copy/Paste/Delete/SelectAll, suppresses fallback.
    fx.plain.set_selection(TextRange::new(0, 5));
    let inside_x = 20.0 + text_width(fx.robot.shell_mut(), "al");
    right_click(&mut fx.robot, inside_x, 30.0);
    assert_eq!(
        fx.plain.selection(),
        TextRange::new(0, 5),
        "right-click inside selection preserves it"
    );
    assert!(
        !fx.robot.find_by_text("Copy").exists(),
        "claiming native menu suppresses in-tree fallback"
    );
    let req = fx
        .handler
        .requests
        .borrow()
        .last()
        .copied()
        .expect("native handler received request");
    assert_eq!(
        req.mutability,
        TextMenuMutability::Editable,
        "editable target"
    );
    assert_eq!(req.privacy, TextMenuPrivacy::Plain, "plain target");
    assert!(
        req.pointer_position.is_some(),
        "right-click supplies pointer pos"
    );
    assert!(req.actions.contains(TextMenuAction::Cut), "Cut offered");
    assert!(req.actions.contains(TextMenuAction::Copy), "Copy offered");
    assert!(req.actions.contains(TextMenuAction::Paste), "Paste offered");
    assert!(
        req.actions.contains(TextMenuAction::Delete),
        "Delete offered"
    );
    assert!(
        req.actions.contains(TextMenuAction::SelectAll),
        "SelectAll offered"
    );

    // Native menu action dispatch: Delete, Undo, Redo, Paste.
    assert!(
        fx.robot
            .shell_mut()
            .on_text_menu_action(TextMenuAction::Delete),
        "Delete action removes selected text"
    );
    assert_eq!(fx.plain.text(), " beta", "Delete removed 'alpha'");
    assert!(
        fx.robot
            .shell_mut()
            .on_text_menu_action(TextMenuAction::Undo),
        "Undo action restores deleted text"
    );
    assert_eq!(fx.plain.text(), "alpha beta", "Undo restored text");
    assert!(
        fx.robot
            .shell_mut()
            .on_text_menu_action(TextMenuAction::Redo),
        "Redo reapplies deletion"
    );
    assert_eq!(fx.plain.text(), " beta", "Redo reapplied deletion");
    assert!(
        fx.robot
            .shell_mut()
            .on_text_menu_action(TextMenuAction::Paste),
        "Paste inserts clipboard"
    );
    assert_eq!(
        fx.plain.text(),
        "CLIP beta",
        "Paste inserted clipboard text"
    );

    // Secure field: Cut/Copy withheld, privacy == Secure.
    fx.secret.set_selection(TextRange::new(0, 4));
    right_click(&mut fx.robot, 28.0, 66.0);
    let sec_req = fx
        .handler
        .requests
        .borrow()
        .last()
        .copied()
        .expect("secure menu request");
    assert_eq!(sec_req.privacy, TextMenuPrivacy::Secure, "secure target");
    assert!(
        !sec_req.actions.contains(TextMenuAction::Cut),
        "Cut withheld"
    );
    assert!(
        !sec_req.actions.contains(TextMenuAction::Copy),
        "Copy withheld"
    );
    assert!(
        sec_req.actions.contains(TextMenuAction::Delete),
        "Delete still allowed on secure selection"
    );
}

#[test]
fn platform_text_menu_hook_handles_readonly_fallback_and_focus_loss() {
    let mut fx = menu_fixture();

    // Read-only SelectionContainer: mutability == ReadOnly, SelectAll & Copy dispatch.
    right_click(&mut fx.robot, 28.0, 102.0);
    let ro_req = fx
        .handler
        .requests
        .borrow()
        .last()
        .copied()
        .expect("selection container request");
    assert_eq!(
        ro_req.mutability,
        TextMenuMutability::ReadOnly,
        "SelectionContainer reports ReadOnly"
    );
    assert!(
        ro_req.actions.contains(TextMenuAction::SelectAll),
        "SelectAll offered on unselected container"
    );
    assert!(
        fx.robot
            .shell_mut()
            .on_text_menu_action(TextMenuAction::SelectAll),
        "SelectAll dispatches to active SelectionContainer"
    );
    assert!(
        fx.robot
            .shell_mut()
            .on_text_menu_action(TextMenuAction::Copy),
        "Copy dispatches to active SelectionContainer"
    );
    let copied = fx
        .robot
        .shell_mut()
        .app_context()
        .enter(clipboard_read_text);
    assert_eq!(
        copied.as_deref(),
        Some("readonly words"),
        "SelectionContainer Copy writes selected text to clipboard"
    );

    // When native handler declines, fallback menu opens and focus loss dismisses it.
    fx.handler.claim.set(false);
    right_click(&mut fx.robot, 28.0, 30.0);
    assert!(
        fx.robot.find_by_text("Select all").exists(),
        "declining native handler opens fallback menu"
    );
    let dismissals_before = fx.handler.dismissals.get();
    fx.other_focus
        .request_focus()
        .expect("move focus to second field");
    fx.robot.wait_for_motion();
    assert!(
        !fx.robot.find_by_text("Select all").exists(),
        "focus loss must dismiss fallback menu"
    );
    assert!(
        fx.handler.dismissals.get() > dismissals_before,
        "focus loss notifies native menu handler to dismiss"
    );
}

#[test]
fn soft_wrapped_ime_caret_geometry_and_grapheme_safe_handle_clamping() {
    let text = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen";
    let mut field = FocusedField::new(
        text,
        BasicTextFieldOptions {
            line_limits: TextFieldLineLimits::MultiLine {
                min_lines: 1,
                max_lines: 8,
            },
            ..BasicTextFieldOptions::default()
        },
    );
    field.shell.update();

    let geom = field
        .shell
        .ime_caret_geometry()
        .expect("wrapped field exposes geometry");
    assert!(
        geom.lines().len() >= 2,
        "narrow field must wrap into multiple lines, got {:?}",
        geom.lines()
    );
    let line0_end = geom.lines()[0].char_end;
    let line1_start = geom.lines()[1].char_start;
    let first_only = geom.selection_rects(0, line0_end);
    assert_eq!(
        first_only.len(),
        1,
        "selecting first wrapped line yields 1 rect, got {first_only:?}"
    );
    let cross = geom.selection_rects(1, line1_start + 2);
    assert_eq!(
        cross.len(),
        2,
        "selecting across wrap boundary yields 2 rects, got {cross:?}"
    );
    assert!(
        cross[1].y > cross[0].y,
        "second wrapped line rect sits below first"
    );
    let hit_line1 = geom.closest_character(Point::new(cross[1].x + 1.0, cross[1].y + 4.0));
    assert!(
        hit_line1.is_some_and(|index| index >= line1_start),
        "hit on second wrapped line resolves into line 1, got {hit_line1:?}"
    );

    // Multi-byte UTF-8 / emoji handle clamping never splits a code point.
    let emoji = "a😀b";
    let emoji_end = 1 + "😀".len();
    let (start, end) = selection_after_handle_drag_in_text(
        emoji,
        HandleKind::SelectionStart,
        emoji_end,
        emoji.len(),
    );
    assert!(
        emoji.is_char_boundary(start) && emoji.is_char_boundary(end) && start < end,
        "start handle clamped to valid char boundary before emoji: ({start}, {end})"
    );
    assert_eq!((start, end), (1, emoji_end), "keeps at least one grapheme");

    let (start2, end2) = selection_after_handle_drag_in_text(emoji, HandleKind::SelectionEnd, 1, 0);
    assert!(
        emoji.is_char_boundary(start2) && emoji.is_char_boundary(end2) && start2 < end2,
        "end handle clamped to valid char boundary after emoji: ({start2}, {end2})"
    );
    assert_eq!(
        (start2, end2),
        (1, emoji_end),
        "keeps at least one grapheme"
    );
}

#[test]
fn selection_container_touch_handles_hide_when_scrolled_out_of_clip() {
    let scroll_slot = Rc::new(Cell::new(None::<ScrollState>));
    let captured_scroll = Rc::clone(&scroll_slot);
    let mut robot = create_headless_robot_test(360, 260, move || {
        let scroll = remember(|| ScrollState::new(0.0)).with(|state| *state);
        captured_scroll.set(Some(scroll));
        Column(
            Modifier::empty()
                .offset(40.0, 80.0)
                .size(Size::new(300.0, 80.0))
                .vertical_scroll(scroll, false),
            ColumnSpec::default(),
            || {
                SelectionContainer(Modifier::empty(), || {
                    Text(
                        "alpha beta gamma",
                        Modifier::empty().size(Size::new(240.0, 24.0)),
                        TextStyle::default(),
                    );
                });
                cranpose_ui::Spacer(Modifier::empty().height(300.0));
            },
        );
    });
    robot.wait_for_idle();
    let scroll = scroll_slot.get().expect("scroll state");
    let handle_width = 2.0 * (HANDLE_RADIUS + HANDLE_GRAB_SLOP);
    let visible_handles = |robot: &mut RobotTestRule<TestRenderer>| {
        robot
            .shell_mut()
            .scene()
            .hit_targets()
            .iter()
            .filter(|target| {
                (target.rect.width - handle_width).abs() < 1.0
                    && target.rect.height > 48.0
                    && target.rect.x > -1000.0
                    && target.rect.y > -1000.0
            })
            .count()
    };
    assert_eq!(
        visible_handles(&mut robot),
        0,
        "no selection handles before touch selection"
    );

    // Long-press via touch inside the viewport raises start & end handles.
    robot.shell_mut().set_pointer_source(PointerSource::Touch);
    robot.mouse_move(50.0, 90.0);
    robot.mouse_down();
    for _ in 0..40 {
        robot.advance_time(16_000_000);
    }
    robot.mouse_up();
    robot.wait_for_motion();
    assert_eq!(
        visible_handles(&mut robot),
        2,
        "visible touch selection shows both start and end handles on screen"
    );

    // Scroll text completely above the clip viewport: both handles move out of
    // sight (their popups shift to -1e6 off-screen coordinates).
    scroll.scroll_to(60.0);
    robot.advance_time(16_666_667);
    robot.wait_for_idle();
    assert_eq!(
        visible_handles(&mut robot),
        0,
        "both touch handles must move out of sight once scrolled past the viewport clip"
    );

    // Scroll back into view: handles return.
    scroll.scroll_to(0.0);
    robot.advance_time(16_666_667);
    robot.wait_for_idle();
    assert_eq!(
        visible_handles(&mut robot),
        2,
        "both handles return when text scrolls back into view"
    );
}

#[test]
fn selection_container_touch_handle_drag_extends_and_clamps_without_crossover() {
    let mut robot = create_headless_robot_test(400, 260, || {
        SelectionContainer(Modifier::empty().offset(40.0, 120.0), || {
            Text(
                "alpha 😀 beta gamma",
                Modifier::empty(),
                TextStyle::default(),
            );
        });
    });
    robot.wait_for_idle();

    // Long-press on "alpha" to create a touch selection with start/end handles
    // (positioned at y=120 so the floating menu stays above the line).
    robot.shell_mut().set_pointer_source(PointerSource::Touch);
    robot.mouse_move(50.0, 126.0);
    robot.mouse_down();
    for _ in 0..40 {
        robot.advance_time(16_000_000);
    }
    robot.mouse_up();
    robot.wait_for_motion();

    // Find the end handle (stem + lower dot below y=120) and drag it right past
    // the emoji into "beta", then drag it left past the start handle to verify
    // clamping without crossing over or splitting multi-byte UTF-8.
    let drag_end_handle_and_copy = |robot: &mut RobotTestRule<TestRenderer>,
                                    target_x: fn(f32) -> f32| {
        let handle = find_end_selection_handle(robot, 115.0)
            .expect("end selection handle must be hit-testable");
        let hx = handle.x + handle.width * 0.5;
        let hy = handle.y + handle.height * 0.5;
        robot.mouse_move(hx, hy);
        robot.mouse_down();
        robot.mouse_move(target_x(hx), hy);
        robot.advance_time(16_000_000);
        robot.mouse_up();
        robot.wait_for_motion();
        robot
            .shell_mut()
            .on_key_event(&cranpose_ui::KeyEvent::key_down_with_modifiers(
                Key::C,
                "c",
                Modifiers::COMMAND,
            ));
        robot.shell_mut().app_context().enter(clipboard_read_text)
    };

    let extended = drag_end_handle_and_copy(&mut robot, |x| x + 140.0);
    assert!(
        extended
            .as_deref()
            .is_some_and(|text| text.contains("😀") && text.contains("beta")),
        "dragging the end handle right extends selection across emoji into beta, got {extended:?}"
    );

    // Drag the end handle far left past the start handle: must clamp to at least
    // one grapheme rather than crossing over or collapsing.
    let clamped = drag_end_handle_and_copy(&mut robot, |_| 5.0);
    assert_eq!(
        clamped.as_deref(),
        Some("a"),
        "dragging the end handle past the start edge must clamp to one grapheme without crossover"
    );
}

#[test]
fn large_multiline_ime_caret_geometry_caches_and_handles_empty_lines() {
    let mut empty_line_field = FocusedField::new(
        "ab\n\ncd",
        BasicTextFieldOptions {
            line_limits: TextFieldLineLimits::MultiLine {
                min_lines: 1,
                max_lines: 6,
            },
            ..BasicTextFieldOptions::default()
        },
    );
    empty_line_field.shell.update();
    let empty_geom = empty_line_field
        .shell
        .ime_caret_geometry()
        .expect("empty-line field exposes geometry");
    assert_eq!(empty_geom.lines().len(), 3, "two newlines yield 3 lines");
    assert_eq!(
        empty_geom.selection_rects(0, 2).len(),
        1,
        "selecting line 0 excludes the following empty line"
    );
    assert_eq!(
        empty_geom.selection_rects(1, 5).len(),
        3,
        "selecting across an empty line covers all 3 lines"
    );

    let note: &'static str = (0..300)
        .map(|i| format!("line {i:03}: alpha beta gamma delta"))
        .collect::<Vec<_>>()
        .join("\n")
        .leak();
    let mut large = FocusedField::new(
        note,
        BasicTextFieldOptions {
            line_limits: TextFieldLineLimits::MultiLine {
                min_lines: 1,
                max_lines: 400,
            },
            ..BasicTextFieldOptions::default()
        },
    );
    large.shell.update();
    let first = large
        .shell
        .ime_caret_geometry()
        .expect("300-line note exposes geometry");
    assert_eq!(first.lines().len(), 300, "all 300 lines indexed");
    assert_eq!(
        first.caret_xs().len(),
        note.chars().count() + 1,
        "every character boundary indexed"
    );
    let second = large
        .shell
        .ime_caret_geometry()
        .expect("cached geometry returned on repeat read");
    assert_eq!(first, second, "cache hit matches initial geometry");
    assert_eq!(
        first.caret_xs().as_ptr(),
        second.caret_xs().as_ptr(),
        "cache hit shares the Arc-backed caret table without copying"
    );

    large.type_text("!");
    large.shell.update();
    let after_edit = large
        .shell
        .ime_caret_geometry()
        .expect("geometry updates after edit");
    assert_eq!(
        after_edit.caret_xs().len(),
        note.chars().count() + 2,
        "text edit invalidates cached caret geometry"
    );
}
