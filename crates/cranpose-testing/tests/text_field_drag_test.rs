// A drag that starts in a text field, after Compose: that of a finger scrolls
// what lies around the field, that of a rested finger or of a mouse selects.

use std::{cell::Cell, rc::Rc};

use cranpose_foundation::PointerSource;
use cranpose_testing::robot::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    BasicTextField, BasicTextFieldOptions, BasicTextFieldWithOptions, Modifier, ScrollState, Size,
    Spacer, TextFieldLineLimits, TextFieldState, TextStyle,
    widgets::{Column, ColumnSpec, SelectionContainer},
};

use crate::support_text_field::{RecordingKeyboard, text_width};

const LINE: f32 = 10.0;
const TEXT: &str = "one two three four";

struct Form {
    robot: RobotTestRule<TestRenderer>,
    field: TextFieldState,
    scroll: ScrollState,
}

// A field over content taller than the window, in a column that scrolls.
fn form(field: impl Fn(TextFieldState) + 'static) -> Form {
    let slot: Rc<Cell<Option<(TextFieldState, ScrollState)>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let field = Rc::new(field);
    let robot = create_headless_robot_test(320, 200, move || {
        let state = cranpose_core::remember(|| TextFieldState::new(TEXT)).with(|state| *state);
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        captured.set(Some((state, scroll)));
        let field = Rc::clone(&field);
        Column(
            Modifier::empty()
                .size(Size::new(320.0, 200.0))
                .vertical_scroll(scroll, false),
            ColumnSpec::default(),
            move || {
                field(state);
                Spacer(Modifier::empty().height(600.0));
            },
        );
    });
    let (field, scroll) = slot.get().expect("the form was composed");
    Form {
        robot,
        field,
        scroll,
    }
}

fn plain_form() -> Form {
    form(|state| {
        BasicTextField(
            state,
            Modifier::empty().width(300.0).height(100.0),
            TextStyle::default(),
        );
    })
}

impl Form {
    // The x in the middle of the letter after `prefix`, which ends in a letter:
    // the width of a text leaves out the spaces at its end.
    fn x_after(&mut self, prefix: &str) -> f32 {
        let shell = self.robot.shell_mut();
        text_width(shell, prefix) + text_width(shell, "o") * 0.5
    }

    fn press(&mut self, source: PointerSource, x: f32, y: f32) {
        self.robot.shell_mut().set_pointer_source(source);
        self.robot.mouse_move(x, y);
        self.robot.mouse_down();
    }

    // Moves the pointer that is down in small steps, a frame each.
    fn drag_to(&mut self, from: (f32, f32), to: (f32, f32)) {
        const STEPS: u8 = 10;
        for step in 1..=STEPS {
            let part = f32::from(step) / f32::from(STEPS);
            self.robot.mouse_move(
                from.0 + (to.0 - from.0) * part,
                from.1 + (to.1 - from.1) * part,
            );
            self.robot.advance_time(16_000_000);
        }
    }

    fn lift(&mut self) {
        self.robot.mouse_up();
        self.robot.wait_for_motion();
    }

    fn rest(&mut self, millis: u64) {
        for _ in 0..millis.div_ceil(16) {
            self.robot.advance_time(16_000_000);
        }
    }

    fn tap(&mut self, x: f32, y: f32) {
        self.press(PointerSource::Touch, x, y);
        self.lift();
    }

    fn selection(&self) -> (usize, usize) {
        let selection = self.field.selection();
        (selection.min(), selection.max())
    }

    fn focused(&mut self) -> bool {
        self.robot.shell_mut().ime_editor_state().is_some()
    }

    fn shows(&mut self, text: &str) -> bool {
        self.robot.get_all_text().iter().any(|shown| shown == text)
    }
}

#[test]
fn the_drag_of_a_finger_from_the_focused_field_scrolls_the_form() {
    let mut form = plain_form();
    let x = form.x_after("one") + 2.0;
    form.tap(x, LINE);
    assert!(form.focused());
    assert_eq!(form.selection(), (4, 4), "the tap places the caret");

    form.press(PointerSource::Touch, x, 90.0);
    form.drag_to((x, 90.0), (x + 20.0, 10.0));
    let scrolled = form.scroll.value_non_reactive();
    form.lift();
    assert!(scrolled > 50.0, "the form scrolled by {scrolled}");
    assert_eq!(form.selection(), (4, 4), "the caret stays");
    assert!(form.focused(), "the field keeps the focus");
}

#[test]
fn the_drag_of_a_finger_gives_a_field_no_focus() {
    let mut form = plain_form();
    form.press(PointerSource::Touch, 40.0, 90.0);
    assert!(!form.focused(), "a press alone takes no focus");
    form.drag_to((40.0, 90.0), (40.0, 10.0));
    form.lift();
    assert!(form.scroll.value_non_reactive() > 50.0);
    assert!(!form.focused());
}

#[test]
fn the_drag_of_a_finger_that_rested_selects_by_words() {
    let mut form = plain_form();
    let (one, three) = (form.x_after(""), form.x_after("one two t"));
    form.press(PointerSource::Touch, one, LINE);
    form.rest(500);
    assert!(form.focused(), "the long press takes the focus");
    assert_eq!(form.selection(), (0, 3));
    assert!(
        !form.shows("Copy"),
        "the menu waits for the end of the drag"
    );

    form.drag_to((one, LINE), (three, LINE + 60.0));
    assert_eq!(form.selection(), (0, 13), "the drag selects whole words");
    form.lift();
    assert_eq!(form.selection(), (0, 13));
    assert!(form.shows("Copy"), "the menu opens at the end of the drag");
    let scrolled = form.scroll.value_non_reactive();
    assert!(scrolled < 0.5, "the form scrolled by {scrolled}");
}

#[test]
fn the_keyboard_opens_as_the_finger_lifts_after_its_long_press() {
    let mut form = plain_form();
    let keyboard = Rc::new(RecordingKeyboard::default());
    form.robot
        .shell_mut()
        .set_platform_text_input(Rc::<RecordingKeyboard>::clone(&keyboard));
    form.press(PointerSource::Touch, 40.0, LINE);
    form.rest(500);
    assert!(form.focused());
    assert!(keyboard.calls.borrow().is_empty(), "the finger still rests");
    form.lift();
    assert_eq!(*keyboard.calls.borrow(), ["show"]);
}

#[test]
fn a_long_press_past_the_end_of_the_text_opens_the_menu_of_the_caret() {
    let mut form = plain_form();
    form.press(PointerSource::Touch, 280.0, LINE);
    form.rest(500);
    assert_eq!(form.selection(), (TEXT.len(), TEXT.len()));
    form.lift();
    assert!(form.focused());
    assert!(form.shows("Select all"));
    assert!(!form.shows("Copy"));
}

#[test]
fn the_drag_of_a_mouse_selects_at_once() {
    let mut form = plain_form();
    let (one, three) = (form.x_after("on"), form.x_after("one two t"));
    form.press(PointerSource::Mouse, one - 1.0, LINE);
    form.drag_to((one - 1.0, LINE), (three - 1.0, LINE + 60.0));
    form.lift();
    assert_eq!(form.selection(), (2, 9), "letters, not words");
    let scrolled = form.scroll.value_non_reactive();
    assert!(scrolled < 0.5, "the form scrolled by {scrolled}");
}

#[test]
fn the_drag_of_a_double_tap_selects_by_words() {
    let mut form = plain_form();
    let (one, three) = (form.x_after(""), form.x_after("one two t"));
    form.press(PointerSource::Touch, one, LINE);
    form.robot.mouse_up();
    form.press(PointerSource::Touch, one, LINE);
    assert_eq!(form.selection(), (0, 3));
    form.drag_to((one, LINE), (three, LINE));
    form.lift();
    assert_eq!(form.selection(), (0, 13));
}

#[test]
fn a_finger_drags_the_text_that_is_longer_than_its_line() {
    let mut form = form(|state| {
        BasicTextFieldWithOptions(
            state,
            Modifier::empty().width(80.0),
            BasicTextFieldOptions {
                line_limits: TextFieldLineLimits::SingleLine,
                ..BasicTextFieldOptions::default()
            },
        );
    });
    form.field.edit(|buffer| buffer.place_cursor_before_char(0));
    form.robot.wait_for_idle();

    form.press(PointerSource::Touch, 70.0, LINE);
    form.drag_to((70.0, LINE), (10.0, LINE + 8.0));
    form.lift();
    assert_eq!(form.selection(), (0, 0), "the drag moves no caret");
    form.tap(1.0, LINE);
    let (caret, _) = form.selection();
    assert!(caret > 2, "the text moved under the finger, caret {caret}");
}

#[test]
fn a_finger_that_scrolls_leaves_the_field_of_a_selection_container_its_focus() {
    let mut form = form(|state| {
        SelectionContainer(Modifier::empty(), move || {
            BasicTextField(
                state,
                Modifier::empty().width(300.0).height(100.0),
                TextStyle::default(),
            );
        });
    });
    let x = form.x_after("one") + 2.0;
    form.tap(x, LINE);
    assert!(form.focused(), "the tap is for the field");
    assert_eq!(form.selection(), (4, 4));
    form.press(PointerSource::Touch, x, 90.0);
    form.drag_to((x, 90.0), (x, 10.0));
    form.lift();
    assert!(form.focused());
}
