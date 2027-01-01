// The menu that a secondary click opens in a text field and in a
// `SelectionContainer`, after Compose: at the click, with what can act.

use std::{cell::Cell, rc::Rc};

use cranpose_foundation::PointerSource;
use cranpose_testing::{
    robot::{RobotTestRule, TestRenderer, create_headless_robot_test},
    robot_assertions::find_semantics_node,
};
use cranpose_ui::{
    BasicSecureTextField, BasicTextField, Key, KeyEvent, KeyEventType, LayoutDirection, Modifier,
    Modifiers, PointerButton, ProvideLayoutDirection, Rect, SecureTextFieldOptions, SemanticsNode,
    SemanticsWidgetRole, Text, TextEditingPlatform, TextFieldState, TextRange, TextStyle,
    clipboard_session::{clipboard_read_text, clipboard_write_text},
    widgets::SelectionContainer,
};

use crate::support_text_field::text_width;

type Robot = RobotTestRule<TestRenderer>;

const TEXT: &str = "one two three";
// The last one is the disc that turns to the next page of a menu.
const MORE: &str = "\u{203A}";
const LABELS: [&str; 7] = ["Cut", "Copy", "Paste", "Select all", "Undo", "Redo", MORE];
const WINDOW_WIDTH: u32 = 800;

fn field_of(window_width: u32, field: fn(TextFieldState)) -> (Robot, TextFieldState) {
    let slot: Rc<Cell<Option<TextFieldState>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let mut robot = create_headless_robot_test(window_width, 400, move || {
        let state = cranpose_core::remember(|| TextFieldState::new(TEXT)).with(|state| *state);
        captured.set(Some(state));
        field(state);
    });
    robot.shell_mut().set_pointer_source(PointerSource::Mouse);
    (robot, slot.get().expect("the field was composed"))
}

fn plain_field(window_width: u32) -> (Robot, TextFieldState) {
    field_of(window_width, |state| {
        BasicTextField(
            state,
            Modifier::empty().offset(100.0, 200.0).width(300.0),
            TextStyle::default(),
        );
    })
}

// The point in the field or the container after `prefix` of its text.
fn after(robot: &mut Robot, prefix: &str) -> (f32, f32) {
    let shell = robot.shell_mut();
    let letter = text_width(shell, "o");
    (100.0 + text_width(shell, prefix) + letter * 0.25, 205.0)
}

fn right_click(robot: &mut Robot, (x, y): (f32, f32)) {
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

// The items of the open menus from left to right.
fn items(robot: &mut Robot) -> Vec<(String, Rect)> {
    let mut items: Vec<(String, Rect)> = robot
        .get_all_rects()
        .into_iter()
        .filter_map(|(rect, text)| Some((text?, rect)))
        .filter(|(text, _)| LABELS.contains(&text.as_str()))
        .collect();
    items.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
    items
}

fn labels(robot: &mut Robot) -> Vec<String> {
    items(robot).into_iter().map(|(label, _)| label).collect()
}

fn choose(robot: &mut Robot, label: &str) {
    let (_, rect) = items(robot)
        .into_iter()
        .find(|(text, _)| text == label)
        .unwrap_or_else(|| panic!("no item {label}"));
    robot.click_at(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
    robot.wait_for_motion();
}

// What a reader gets of the first node that `matches`.
fn read<T>(
    robot: &mut Robot,
    matches: impl Fn(&SemanticsNode) -> bool,
    of: impl Fn(&SemanticsNode) -> T,
) -> Option<T> {
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    let tree = robot
        .shell_mut()
        .semantics_tree()
        .expect("a semantics tree");
    find_semantics_node(tree.root(), &matches).map(of)
}

fn modal_open(robot: &mut Robot) -> bool {
    read(robot, |node| node.details().is_modal, |_| ()).is_some()
}

fn copy_to_clipboard(robot: &mut Robot, text: &str) {
    robot
        .shell_mut()
        .app_context()
        .enter(|| clipboard_write_text(text));
}

fn clipboard(robot: &mut Robot) -> Option<String> {
    robot.shell_mut().app_context().enter(clipboard_read_text)
}

#[test]
fn a_right_click_on_the_selection_of_a_field_offers_all_that_can_act() {
    for platform in [TextEditingPlatform::Standard, TextEditingPlatform::MacOs] {
        let (mut robot, state) = plain_field(WINDOW_WIDTH);
        robot.shell_mut().set_text_editing_platform(platform);
        copy_to_clipboard(&mut robot, "four");
        state.set_selection(TextRange::new(4, 7));
        let at = after(&mut robot, "one t");
        right_click(&mut robot, at);

        let shown = items(&mut robot);
        let labels: Vec<&str> = shown.iter().map(|(label, _)| label.as_str()).collect();
        assert_eq!(labels, ["Cut", "Copy", "Paste", "Select all"]);
        let (left, right) = (shown[0].1.x, shown[3].1.x + shown[3].1.width);
        assert!(left < at.0 && at.0 < right, "{left} to {right} at {at:?}");
        assert!(
            (at.1 - shown[0].1.y).abs() < 60.0,
            "the menu stands at the click, {shown:?}"
        );

        assert!(
            !modal_open(&mut robot),
            "on the web a modal menu takes the focus of the field and with it the menu"
        );

        choose(&mut robot, "Copy");
        assert_eq!(clipboard(&mut robot).as_deref(), Some("two"));
        assert_eq!(state.selection(), TextRange::new(4, 7));
        assert!(items(&mut robot).is_empty(), "an item closes the menu");

        right_click(&mut robot, at);
        choose(&mut robot, "Cut");
        assert_eq!(state.text(), "one  three");
        right_click(&mut robot, (380.0, 205.0));
        assert!(items(&mut robot).iter().any(|(label, _)| label == "Undo"));
        choose(&mut robot, "Paste");
        assert!(state.text().contains("two"), "{}", state.text());
    }
}

#[test]
fn a_reader_runs_each_item_as_a_button() {
    let (mut robot, state) = plain_field(WINDOW_WIDTH);
    // The reader is there before the menu, which comes to it as a change.
    assert!(!modal_open(&mut robot));
    state.set_selection(TextRange::new(4, 7));
    let at = after(&mut robot, "one t");
    right_click(&mut robot, at);
    for label in ["Cut", "Copy", "Select all"] {
        let is_item = |node: &SemanticsNode| {
            node.widget_role == Some(SemanticsWidgetRole::Button)
                && node.accessibility_label().as_deref() == Some(label)
        };
        let run = read(&mut robot, is_item, |node| node.details().on_click.clone()).flatten();
        let run = run.unwrap_or_else(|| panic!("a reader finds no button {label}"));
        if label == "Select all" {
            robot.shell_mut().debug_enter_app_context(|| run.invoke());
        }
    }
    robot.wait_for_motion();
    assert_eq!(state.selection(), TextRange::new(0, TEXT.len()));
}

#[test]
fn an_item_that_cannot_act_is_left_out() {
    for platform in [TextEditingPlatform::Standard, TextEditingPlatform::MacOs] {
        let (mut robot, state) = plain_field(WINDOW_WIDTH);
        robot.shell_mut().set_text_editing_platform(platform);
        right_click(&mut robot, (380.0, 205.0));
        assert_eq!(labels(&mut robot), ["Select all"], "only a caret");
        choose(&mut robot, "Select all");
        assert_eq!(state.selection(), TextRange::new(0, TEXT.len()));

        let at = after(&mut robot, "one t");
        right_click(&mut robot, at);
        assert_eq!(labels(&mut robot), ["Cut", "Copy"], "the whole text");
    }
}

#[test]
fn a_right_click_beside_the_selection_picks_the_word_on_macos_alone() {
    let (mut mac_robot, mac_state) = plain_field(WINDOW_WIDTH);
    let mac_at = after(&mut mac_robot, "one two t");
    mac_robot
        .shell_mut()
        .set_text_editing_platform(TextEditingPlatform::MacOs);
    mac_state.set_selection(TextRange::new(0, 3));
    right_click(&mut mac_robot, mac_at);
    assert_eq!(
        mac_state.selection(),
        TextRange::new(8, 13),
        "on macOS right-clicking outside a selection selects the word under the cursor"
    );

    let (mut std_robot, std_state) = plain_field(WINDOW_WIDTH);
    let std_at = after(&mut std_robot, "one two t");
    std_robot
        .shell_mut()
        .set_text_editing_platform(TextEditingPlatform::Standard);
    std_state.set_selection(TextRange::new(0, 3));
    right_click(&mut std_robot, std_at);
    let selection = std_state.selection();
    assert!(
        selection.collapsed() && (8..=13).contains(&selection.start),
        "on standard platforms right-clicking outside a selection places a collapsed caret in 'three', got {selection:?}"
    );
}

#[test]
fn a_secret_is_neither_cut_nor_copied() {
    let (mut robot, state) = field_of(WINDOW_WIDTH, |state| {
        BasicSecureTextField(
            state,
            Modifier::empty().offset(100.0, 200.0).width(300.0),
            SecureTextFieldOptions::default(),
        );
    });
    state.set_selection(TextRange::new(0, 3));
    let at = after(&mut robot, "o");
    right_click(&mut robot, at);
    assert_eq!(labels(&mut robot), ["Select all"]);
}

#[test]
fn a_press_beside_the_menu_closes_it() {
    let (mut robot, state) = plain_field(WINDOW_WIDTH);
    right_click(&mut robot, (380.0, 205.0));
    let caret = state.selection();
    assert!(!items(&mut robot).is_empty());
    robot.click_at(120.0, 205.0);
    robot.wait_for_motion();
    assert!(items(&mut robot).is_empty());
    assert_eq!(state.selection(), caret, "the press is for the menu alone");
}

#[test]
fn a_second_right_click_moves_the_menu() {
    let (mut robot, _) = plain_field(WINDOW_WIDTH);
    right_click(&mut robot, (380.0, 205.0));
    let first = items(&mut robot)[0].1.x;
    right_click(&mut robot, (280.0, 205.0));
    let moved = items(&mut robot)[0].1.x - first;
    assert!((moved + 100.0).abs() < 1.0, "the menu moved by {moved}");
}

#[test]
fn a_right_click_during_a_drag_opens_no_menu() {
    let (mut robot, _) = plain_field(WINDOW_WIDTH);
    robot.mouse_move(120.0, 205.0);
    robot.mouse_down();
    robot
        .shell_mut()
        .primary()
        .mouse_button_pressed(PointerButton::Secondary);
    robot.wait_for_motion();
    assert!(items(&mut robot).is_empty());
}

#[test]
fn a_menu_wider_than_its_window_turns_its_pages() {
    let (mut robot, state) = plain_field(240);
    state.set_selection(TextRange::new(0, 3));
    let at = after(&mut robot, "o");
    right_click(&mut robot, at);
    assert_eq!(labels(&mut robot), ["Cut", "Copy", MORE]);
    choose(&mut robot, MORE);
    assert_eq!(labels(&mut robot), ["Select all", MORE]);
    choose(&mut robot, MORE);
    assert_eq!(labels(&mut robot), ["Cut", "Copy", MORE]);
}

#[test]
fn a_right_click_in_a_selection_container_offers_copy_and_select_all() {
    let mut robot = create_headless_robot_test(800, 400, || {
        SelectionContainer(Modifier::empty().offset(100.0, 200.0), || {
            Text(TEXT, Modifier::empty(), TextStyle::default());
        });
    });
    robot.shell_mut().set_pointer_source(PointerSource::Mouse);
    let at = after(&mut robot, "one t");
    right_click(&mut robot, at);
    let picks = TextEditingPlatform::current() == TextEditingPlatform::MacOs;
    let offered: &[&str] = if picks {
        &["Copy", "Select all"]
    } else {
        &["Select all"]
    };
    assert_eq!(labels(&mut robot), offered);
    choose(&mut robot, "Select all");
    assert!(items(&mut robot).is_empty());

    right_click(&mut robot, at);
    assert_eq!(labels(&mut robot), ["Copy"], "all is selected");
    choose(&mut robot, "Copy");
    assert_eq!(clipboard(&mut robot).as_deref(), Some(TEXT));
}

fn press(robot: &mut Robot, key: Key) -> bool {
    let event = KeyEvent::new(key, "", Modifiers::NONE, KeyEventType::KeyDown);
    let taken = robot.shell_mut().primary().on_key_event(&event);
    robot.wait_for_motion();
    taken
}

// A right click on "two", whose menu reads Cut, Copy, Paste, Select all.
fn menu_over_two(robot: &mut Robot, state: TextFieldState) {
    copy_to_clipboard(robot, "four");
    state.set_selection(TextRange::new(4, 7));
    let at = after(robot, "one t");
    right_click(robot, at);
}

#[test]
fn the_arrows_choose_an_item_and_the_text_keeps_its_caret() {
    let (mut robot, state) = plain_field(WINDOW_WIDTH);
    menu_over_two(&mut robot, state);
    for key in [Key::DirectionDown, Key::DirectionRight] {
        assert!(press(&mut robot, key));
    }
    assert_eq!(
        state.selection(),
        TextRange::new(4, 7),
        "the menu has the keys"
    );
    assert!(press(&mut robot, Key::Enter));
    assert_eq!(clipboard(&mut robot).as_deref(), Some("two"), "Copy");
    assert!(items(&mut robot).is_empty(), "the item closes the menu");

    assert!(press(&mut robot, Key::DirectionRight));
    assert_eq!(
        state.selection(),
        TextRange::new(7, 7),
        "a closed menu leaves the keys to the text"
    );
}

#[test]
fn the_keys_go_round_the_menu_and_turn_its_pages() {
    let (mut robot, state) = plain_field(240);
    state.set_selection(TextRange::new(0, 3));
    let at = after(&mut robot, "o");
    right_click(&mut robot, at);
    assert_eq!(labels(&mut robot), ["Cut", "Copy", MORE]);
    assert!(press(&mut robot, Key::DirectionUp), "from the last item");
    assert_eq!(labels(&mut robot), ["Select all", MORE]);
    assert!(press(&mut robot, Key::Tab), "to the first one");
    assert_eq!(labels(&mut robot), ["Cut", "Copy", MORE]);
    assert!(press(&mut robot, Key::MoveEnd));
    assert!(press(&mut robot, Key::Spacebar));
    assert_eq!(state.selection(), TextRange::new(0, TEXT.len()));
    assert_eq!(state.text(), TEXT, "the space bar types nothing");
}

#[test]
fn the_arrows_of_a_right_to_left_menu_go_as_it_reads() {
    let (mut robot, state) = field_of(WINDOW_WIDTH, |state| {
        ProvideLayoutDirection(LayoutDirection::Rtl, move || {
            BasicTextField(
                state,
                Modifier::empty().absolute_offset(100.0, 200.0).width(300.0),
                TextStyle::default(),
            );
        });
    });
    copy_to_clipboard(&mut robot, "four");
    state.set_selection(TextRange::new(0, TEXT.len()));
    right_click(&mut robot, (105.0, 205.0));
    let shown = labels(&mut robot);
    assert!(!shown.is_empty(), "no menu at the field");
    assert!(press(&mut robot, Key::DirectionLeft));
    assert!(press(&mut robot, Key::DirectionLeft));
    assert!(press(&mut robot, Key::Enter));
    assert_eq!(
        clipboard(&mut robot).as_deref(),
        Some(TEXT),
        "Copy of {shown:?}"
    );
}

#[test]
fn enter_closes_a_menu_without_a_marked_item() {
    let (mut robot, state) = plain_field(WINDOW_WIDTH);
    menu_over_two(&mut robot, state);
    assert!(press(&mut robot, Key::Enter));
    assert!(items(&mut robot).is_empty());
    assert_eq!(state.text(), TEXT);
}

#[test]
fn an_item_is_pressed_over_its_whole_height() {
    let (mut robot, state) = plain_field(WINDOW_WIDTH);
    menu_over_two(&mut robot, state);
    let (label, rect) = items(&mut robot).swap_remove(1);
    assert_eq!(label, "Copy");
    robot.click_at(rect.x + rect.width * 0.5, rect.y - 8.0);
    robot.wait_for_motion();
    assert_eq!(clipboard(&mut robot).as_deref(), Some("two"));
}
