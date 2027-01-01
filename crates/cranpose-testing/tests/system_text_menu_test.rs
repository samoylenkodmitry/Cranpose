// Cranpose draws the edit menu of a text whatever opens it. The system's menu
// comes from the three dots at the end of the drawn one.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::PointerSource;
use cranpose_core::remember;
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    BasicTextField, FocusRequester, Key, KeyEvent, KeyEventType, Modifier, Modifiers, Point,
    PointerButton, Size, Text, TextFieldState, TextMenuAction, TextMenuMutability, TextMenuRequest,
    TextRange, TextStyle,
    widgets::{Column, ColumnSpec, SelectionContainer},
};

use crate::support_text_field::{
    RecordingMenuHandler, open_system_menu, system_menu_control, text_width,
};

const TEXT: &str = "alpha beta gamma";
const ARTICLE: &str = "readonly words";

struct Form {
    robot: RobotTestRule<TestRenderer>,
    field: TextFieldState,
    other: FocusRequester,
    system: RecordingMenuHandler,
}

impl Form {
    fn new() -> Self {
        let slot: Rc<Cell<Option<TextFieldState>>> = Rc::default();
        let other = FocusRequester::new();
        let (captured, requester) = (Rc::clone(&slot), other.clone());
        let mut robot = create_headless_robot_test(500, 320, move || {
            let field = remember(|| TextFieldState::new(TEXT)).with(|state| *state);
            let second = remember(|| TextFieldState::new("")).with(|state| *state);
            captured.set(Some(field));
            let requester = requester.clone();
            Column(
                Modifier::empty().offset(20.0, 120.0),
                ColumnSpec::default(),
                move || {
                    let line = Modifier::empty().size(Size::new(300.0, 30.0));
                    BasicTextField(field, line.clone(), TextStyle::default());
                    SelectionContainer(Modifier::empty(), || {
                        let line = Modifier::empty().size(Size::new(300.0, 30.0));
                        Text(ARTICLE, line, TextStyle::default());
                    });
                    let line = line.focus_requester(&requester);
                    BasicTextField(second, line, TextStyle::default());
                },
            );
        });
        robot.wait_for_idle();
        let system = RecordingMenuHandler::offering();
        robot.shell_mut().set_platform_text_menu(system.clone());
        Self {
            robot,
            field: slot.get().expect("the form was composed"),
            other,
            system,
        }
    }

    // A finger rests on the first word of the line at `y` until it is selected.
    fn hold_first_word(&mut self, y: f32) {
        let shell = self.robot.shell_mut();
        shell.set_pointer_source(PointerSource::Touch);
        let x = 20.0 + text_width(shell, "al");
        self.robot.mouse_move(x, y);
        self.robot.mouse_down();
        for _ in 0..40 {
            self.robot.advance_time(16_000_000);
        }
        self.robot.mouse_up();
        self.robot.wait_for_motion();
    }

    fn select_first_word(&mut self) {
        self.hold_first_word(128.0);
        assert_eq!(self.field.selection(), TextRange::new(0, 5));
    }

    fn right_click(&mut self, at: Point) {
        self.robot
            .shell_mut()
            .set_pointer_source(PointerSource::Mouse);
        self.robot.mouse_move(at.x, at.y);
        let mut window = self.robot.shell_mut().primary();
        window.mouse_button_pressed(PointerButton::Secondary);
        window.mouse_button_released(PointerButton::Secondary);
        self.robot.wait_for_motion();
    }

    fn press(&mut self, key: Key, modifiers: Modifiers) -> bool {
        let event = KeyEvent::new(key, "", modifiers, KeyEventType::KeyDown);
        let taken = self.robot.shell_mut().primary().on_key_event(&event);
        self.robot.wait_for_motion();
        taken
    }

    fn requests(&self) -> Vec<TextMenuRequest> {
        self.system.requests.borrow().clone()
    }

    fn draws_a_menu(&mut self) -> bool {
        self.robot.find_by_text("Select all").exists()
    }
}

#[test]
fn a_finger_gets_the_drawn_menu_and_its_dots_open_the_one_of_the_system() {
    let mut form = Form::new();
    form.select_first_word();
    assert!(form.requests().is_empty(), "nothing asks the system yet");
    assert!(form.draws_a_menu());

    open_system_menu(&mut form.robot);
    let requests = form.requests();
    assert_eq!(requests.len(), 1, "one menu, asked for once: {requests:?}");
    assert_eq!(requests[0].mutability, TextMenuMutability::Editable);
    assert_eq!(requests[0].pointer_position, None);
    assert!(requests[0].actions.contains(TextMenuAction::Copy));
    let over = requests[0].anchor_rect;
    let word = text_width(form.robot.shell_mut(), "alpha");
    assert!(
        (over.x - 20.0).abs() < 1.0,
        "from the word's start: {over:?}"
    );
    assert!((over.width - word).abs() < 2.0, "to its end: {over:?}");
    assert!(!form.draws_a_menu(), "one menu shows at a time");
    assert_eq!(form.field.selection(), TextRange::new(0, 5));
}

#[test]
fn a_right_click_and_the_menu_key_get_the_drawn_menu_too() {
    let mut form = Form::new();
    form.field.set_selection(TextRange::new(0, 5));
    let at = Point::new(20.0 + text_width(form.robot.shell_mut(), "al"), 128.0);
    form.right_click(at);
    assert!(form.requests().is_empty());
    assert!(form.draws_a_menu());
    open_system_menu(&mut form.robot);
    let requests = form.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].pointer_position,
        Some(at),
        "where the click was"
    );
    assert!(!form.draws_a_menu());

    assert!(form.press(Key::F10, Modifiers::SHIFT));
    assert_eq!(form.requests().len(), 1);
    assert!(form.draws_a_menu());
}

#[test]
fn a_selection_container_draws_its_menu_and_offers_the_one_of_the_system() {
    let mut form = Form::new();
    form.hold_first_word(158.0);
    assert!(form.requests().is_empty());
    assert!(form.draws_a_menu());

    open_system_menu(&mut form.robot);
    let requests = form.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].mutability, TextMenuMutability::ReadOnly);
    assert!(requests[0].actions.contains(TextMenuAction::Copy));
    assert!(requests[0].anchor_rect.width > 0.0, "{requests:?}");
    assert!(!form.draws_a_menu());
}

#[test]
fn a_system_without_a_menu_for_the_text_gets_no_control() {
    let mut form = Form::new();
    form.system.offers.set(false);
    form.select_first_word();
    assert!(form.draws_a_menu());
    assert_eq!(system_menu_control(&mut form.robot), None);
}

#[test]
fn a_drawn_menu_closes_the_one_of_the_system() {
    let mut form = Form::new();
    form.select_first_word();
    open_system_menu(&mut form.robot);
    let dismissed = form.system.dismissals.get();

    form.field.set_selection(TextRange::new(0, 10));
    form.robot.wait_for_motion();
    assert!(form.draws_a_menu(), "the new selection has its menu");
    assert!(form.system.dismissals.get() > dismissed);
}

#[test]
fn the_menu_of_the_system_leaves_with_the_focus() {
    let mut form = Form::new();
    form.select_first_word();
    open_system_menu(&mut form.robot);
    let dismissed = form.system.dismissals.get();
    form.other
        .request_focus()
        .expect("the second field takes the focus");
    form.robot.wait_for_motion();
    assert!(form.system.dismissals.get() > dismissed);
    assert!(!form.draws_a_menu());
    assert_eq!(form.requests().len(), 1);
}

type KeyboardEdit = fn(&mut Form) -> bool;

#[test]
fn the_menu_of_the_system_leaves_when_the_keyboard_changes_the_text() {
    let edits: [(&str, KeyboardEdit); 4] = [
        ("a composition", |form| {
            let shell = form.robot.shell_mut();
            shell.on_ime_preedit("z", Some((1, 1)))
        }),
        ("a commit", |form| form.robot.shell_mut().on_paste("z")),
        ("a deletion", |form| {
            form.robot.shell_mut().on_ime_delete_surrounding(1, 0)
        }),
        ("a selection", |form| {
            form.robot.shell_mut().on_ime_set_selection(2, 2)
        }),
    ];
    for (name, edit) in edits {
        let mut form = Form::new();
        form.select_first_word();
        open_system_menu(&mut form.robot);
        let dismissed = form.system.dismissals.get();
        let _: bool = form.robot.shell_mut().on_ime_preedit("", None);
        let _: bool = form.robot.shell_mut().on_ime_set_selection(0, 5);
        assert_eq!(
            form.system.dismissals.get(),
            dismissed,
            "a keyboard that changes nothing leaves the menu open"
        );
        assert!(edit(&mut form), "{name} reaches the field");
        assert!(form.system.dismissals.get() > dismissed, "{name}");
    }
}

#[test]
fn the_keyboard_reaches_the_control_of_the_system() {
    let mut form = Form::new();
    form.select_first_word();
    assert!(form.press(Key::F10, Modifiers::SHIFT));
    assert!(
        form.press(Key::DirectionLeft, Modifiers::NONE),
        "the last entry"
    );
    assert!(form.press(Key::Enter, Modifiers::NONE));
    assert_eq!(form.requests().len(), 1);
    assert!(!form.draws_a_menu());
    assert_eq!(form.field.text(), TEXT);
}
