// The handle of a field's caret belongs to the field that holds the focus. It
// takes a press before the field under it does. Once the focus left, it goes
// with the next frame, and a press that comes before that frame reaches the
// field. The same holds for the caret's menu, whose press then does nothing.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::PointerSource;
use cranpose_core::remember;
use cranpose_testing::{RobotTestRule, TestRenderer, create_headless_robot_test};
use cranpose_ui::{
    BasicTextField, Column, ColumnSpec, FocusRequester, ImeEditorState, Modifier, TextFieldState,
    TextStyle,
    text::{AnnotatedString, measure_text},
};
use cranpose_ui_graphics::{Point, Rect, Size};

const FIELD: Size = Size {
    width: 200.0,
    height: 60.0,
};
// How far below the line's bottom the handle's dot hangs.
const DOT_BELOW_LINE: f32 = 10.0;

// A field focused by a click, whose handle covers a part of it, above another
// field.
struct TwoFields {
    robot: RobotTestRule<TestRenderer>,
    other: FocusRequester,
    dot: Point,
}

impl TwoFields {
    fn new(source: PointerSource) -> Self {
        let place = Rc::new(Cell::new(Rect::from_size(Size::default())));
        let other = FocusRequester::new();
        let (report, asked) = (Rc::clone(&place), other.clone());
        let mut robot = create_headless_robot_test(320, 240, move || {
            let (report, asked) = (Rc::clone(&report), asked.clone());
            Column(Modifier::empty(), ColumnSpec::default(), move || {
                let left = remember(|| TextFieldState::new("left")).with(|state| *state);
                let entered = remember(|| TextFieldState::new("entered")).with(|state| *state);
                let modifier = Modifier::empty().size(FIELD);
                BasicTextField(
                    left,
                    modifier.clone().report_window_rect(Rc::clone(&report)),
                    TextStyle::default(),
                );
                BasicTextField(
                    entered,
                    modifier.focus_requester(&asked),
                    TextStyle::default(),
                );
            });
        });
        robot.wait_for_idle();
        let line_height = robot
            .shell_mut()
            .app_context()
            .enter(|| measure_text(&AnnotatedString::from("left"), &TextStyle::default()).height);
        let field = place.get();
        robot.shell_mut().set_pointer_source(source);
        robot.click_at(field.x + 1.0, field.y + 0.5 * line_height);
        robot.wait_for_motion();
        let mut fields = Self {
            robot,
            other,
            dot: Point::new(field.x + 1.0, field.y + line_height + DOT_BELOW_LINE),
        };
        assert!(
            field.contains(fields.dot.x, fields.dot.y) && fields.shows_handle(),
            "the handle of the caret covers a part of its own field"
        );
        fields
    }

    fn shows_handle(&mut self) -> bool {
        let dot = self.dot;
        let targets = self.robot.shell_mut().scene().hit_targets();
        targets
            .iter()
            .any(|target| target.rect.width < FIELD.width && target.rect.contains(dot.x, dot.y))
    }

    fn focus_other(&mut self) {
        self.other
            .request_focus()
            .expect("the other field is attached");
        assert_eq!(
            self.focused_text(),
            "entered",
            "the other field takes the focus"
        );
    }

    fn press_handle(&mut self) {
        self.press(self.dot);
    }

    // Presses and lifts at `at` before the next frame.
    fn press(&mut self, at: Point) {
        let shell = self.robot.shell_mut();
        shell.set_cursor(at.x, at.y);
        shell.pointer_pressed();
        shell.pointer_released();
    }

    fn focused_text(&mut self) -> String {
        self.editor().text
    }

    fn selection(&mut self) -> (usize, usize) {
        let editor = self.editor();
        (editor.selection_start, editor.selection_end)
    }

    fn editor(&mut self) -> ImeEditorState {
        let editor = self.robot.shell_mut().ime_editor_state();
        editor.expect("a field holds the focus")
    }
}

#[test]
fn a_press_on_the_handle_of_a_field_that_lost_the_focus_reaches_the_field() {
    let mut fields = TwoFields::new(PointerSource::Touch);
    fields.focus_other();
    fields.press_handle();
    assert_eq!(
        fields.focused_text(),
        "left",
        "the press focuses the field that the last picture shows there"
    );
}

#[test]
fn the_handle_goes_with_the_first_frame_after_its_field_lost_the_focus() {
    let mut fields = TwoFields::new(PointerSource::Touch);
    fields.focus_other();
    fields.robot.shell_mut().update();
    assert!(
        !fields.shows_handle(),
        "the handle must disappear on focus loss"
    );
}

#[test]
fn the_handle_of_a_focused_field_takes_the_press_before_the_field() {
    for source in [PointerSource::Touch, PointerSource::Stylus] {
        let mut fields = TwoFields::new(source);
        fields.press_handle();
        fields.robot.wait_for_idle();
        assert!(
            fields.robot.find_by_text("Select all").exists(),
            "a tap on the handle opens the caret's menu ({source:?})"
        );
    }
}

#[test]
fn a_press_on_the_menu_of_a_field_that_lost_the_focus_leaves_the_other_field_alone() {
    let mut fields = TwoFields::new(PointerSource::Touch);
    fields.press_handle();
    fields.robot.wait_for_idle();
    let select_all = fields.robot.find_by_text("Select all").bounds();
    let select_all = select_all.expect("the caret's menu shows");
    fields.focus_other();
    let before = fields.selection();
    fields.press(Point::new(
        select_all.x + 0.5 * select_all.width,
        select_all.y + 0.5 * select_all.height,
    ));
    assert_eq!(
        fields.selection(),
        before,
        "the press selects no text of the field that has the focus now"
    );
}
