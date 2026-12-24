// A text of several lines that is taller than its field, after Compose: the field
// shows the start of its text and, with the focus, the line of its caret. A finger
// scrolls the text and then what lies around the field. The limits of its lines
// set the height of the field.

use std::{cell::Cell, rc::Rc};

use cranpose_core::remember;
use cranpose_foundation::PointerSource;
use cranpose_testing::robot::create_headless_robot_test;
use cranpose_ui::{
    BasicTextField, BasicTextFieldOptions, BasicTextFieldWithOptions, Key, Modifier, Modifiers,
    Rect, ScrollState, Size, Spacer, TextFieldLineLimits, TextFieldState, TextStyle,
    text::{AnnotatedString, measure_text},
    widgets::{Column, ColumnSpec},
};

use crate::support_text_field::{COMMAND, FocusedField};

const TWELVE_LINES: &str = "a0\na1\na2\na3\na4\na5\na6\na7\na8\na9\nb0\nb1";

fn line_of(caret: usize) -> usize {
    caret / 3
}

#[test]
fn the_field_shows_the_line_of_its_caret() {
    let mut field = FocusedField::new(TWELVE_LINES, BasicTextFieldOptions::default());
    field.press(Key::MoveEnd, COMMAND);
    field.shell.update();
    field.tap_after("a");
    let first_shown = line_of(field.selection().0);
    assert!(
        (6..12).contains(&first_shown),
        "the last lines show, from {first_shown}"
    );

    for _ in 0..first_shown + 2 {
        field.press(Key::DirectionUp, Modifiers::NONE);
        field.shell.update();
    }
    assert_eq!(line_of(field.selection().0), 0);
    field.tap_after("a");
    assert_eq!(line_of(field.selection().0), 0, "the first lines show");
}

#[test]
fn a_finger_scrolls_the_text_and_then_the_form() {
    let slot: Rc<Cell<Option<(TextFieldState, ScrollState)>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let mut robot = create_headless_robot_test(320, 200, move || {
        let state = remember(|| TextFieldState::new(TWELVE_LINES)).with(|state| *state);
        let scroll = cranpose_ui::rememberScrollState!(0.0);
        captured.set(Some((state, scroll)));
        Column(
            Modifier::empty()
                .size(Size::new(320.0, 200.0))
                .vertical_scroll(scroll, false),
            ColumnSpec::default(),
            move || {
                let modifier = Modifier::empty().size(Size::new(300.0, 100.0));
                BasicTextField(state, modifier, TextStyle::default());
                Spacer(Modifier::empty().height(600.0));
            },
        );
    });
    let (field, scroll) = slot.get().expect("the form was composed");
    robot.wait_for_idle();
    robot.shell_mut().set_pointer_source(PointerSource::Touch);
    robot.click_at(5.0, 5.0);
    let caret = field.selection().start;
    assert_eq!(line_of(caret), 0, "a field shows the start of its text");
    let mut drag_up = |distance: u8| {
        robot.mouse_move(5.0, 90.0);
        robot.mouse_down();
        for step in 1..=distance / 8 {
            robot.mouse_move(5.0, 90.0 - 8.0 * f32::from(step));
            robot.advance_time(16_000_000);
        }
        // The finger rests, so no fling follows.
        for _ in 0..10 {
            robot.advance_time(16_000_000);
        }
        robot.mouse_up();
        robot.wait_for_motion();
    };

    drag_up(48);
    assert_eq!(scroll.value_non_reactive(), 0.0, "the field took the drag");
    for _ in 0..6 {
        drag_up(80);
    }
    let scrolled = scroll.value_non_reactive();
    assert!(scrolled > 50.0, "the form scrolled by {scrolled}");
    assert_eq!(field.selection().start, caret, "the caret stays");
}

#[test]
fn the_limits_of_its_lines_set_the_height_of_a_field() {
    let limits = TextFieldLineLimits::MultiLine {
        min_lines: 2,
        max_lines: 4,
    };
    let height_of = |text: &'static str| {
        let place = Rc::new(Cell::new(Rect::from_size(Size::default())));
        let report = Rc::clone(&place);
        let mut robot = create_headless_robot_test(320, 400, move || {
            let state = remember(|| TextFieldState::new(text)).with(|state| *state);
            BasicTextFieldWithOptions(
                state,
                Modifier::empty()
                    .width(300.0)
                    .report_window_rect(Rc::clone(&report)),
                BasicTextFieldOptions {
                    line_limits: limits,
                    ..BasicTextFieldOptions::default()
                },
            );
        });
        robot.wait_for_idle();
        let mut height = |text: &str| {
            let text = AnnotatedString::from(text);
            robot
                .shell_mut()
                .app_context()
                .enter(|| measure_text(&text, &TextStyle::default()).height)
        };
        (
            place.get().height,
            height("a"),
            height("a\na") - height("a"),
        )
    };
    for (text, lines) in [("a", 2.0), ("a\nb\nc", 3.0), (TWELVE_LINES, 4.0)] {
        let (height, first, further) = height_of(text);
        let expected = first + further * (lines - 1.0);
        assert!(
            (height - expected).abs() < 1.0,
            "{lines} lines are {expected} tall, the field {height}"
        );
    }
}
