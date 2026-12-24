//! `LiquidWheelPicker` through the headless robot: the wheel reads its
//! option, a drag selects the option it comes to rest on, a reader adjusts
//! it, and a new selection from the caller turns it.

use std::{cell::Cell, rc::Rc};

use cranpose_core::{MutableState, rememberMutableStateOf};
use cranpose_liquid::prelude::*;
use cranpose_testing::{
    PlacedSemanticsNode, RobotTestRule, TestRenderer, create_headless_robot_test,
    placed_semantics_from_shell,
};
use cranpose_ui::{Modifier, execute_draw_commands};
use cranpose_ui_graphics::DrawPrimitive;

use crate::reader::boxes;

const FRUITS: [&str; 7] = [
    "Apple", "Banana", "Cherry", "Grape", "Lemon", "Mango", "Orange",
];

struct Screen {
    robot: RobotTestRule<TestRenderer>,
    selected: MutableState<usize>,
    reported: Rc<Cell<usize>>,
}

fn screen(initial: usize) -> Screen {
    let slot: Rc<Cell<Option<MutableState<usize>>>> = Rc::default();
    let captured = Rc::clone(&slot);
    let reported = Rc::new(Cell::new(0));
    let counter = Rc::clone(&reported);
    let mut robot = create_headless_robot_test(360, 300, move || {
        let captured = Rc::clone(&captured);
        let counter = Rc::clone(&counter);
        LiquidTheme(LiquidThemeSpec::default(), move || {
            let selected = rememberMutableStateOf(move || initial);
            captured.set(Some(selected));
            let counter = Rc::clone(&counter);
            LiquidWheelPicker(
                Modifier::empty().width(300.0),
                "Fruit",
                &FRUITS,
                selected.get(),
                move |next| {
                    counter.set(counter.get() + 1);
                    selected.set(next);
                },
            );
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    let selected = slot
        .take()
        .expect("the composition remembered the selection");
    Screen {
        robot,
        selected,
        reported,
    }
}

impl Screen {
    fn wheel(&mut self) -> PlacedSemanticsNode {
        let tree = placed_semantics_from_shell(self.robot.shell_mut()).expect("semantics");
        tree.flatten()
            .into_iter()
            .find(|node| node.label.as_deref() == Some("Fruit"))
            .cloned()
            .expect("the wheel named Fruit")
    }

    fn showing(&mut self) -> Option<String> {
        self.wheel().state_description
    }
}

#[test]
fn the_wheel_reads_its_option_and_reports_nothing_at_rest() {
    let mut screen = screen(3);
    assert_eq!(screen.showing().as_deref(), Some("Grape"));
    assert_eq!(
        screen.reported.get(),
        0,
        "a wheel at rest on the selection reports nothing"
    );
}

// The smallest and the largest size in which `robot` draws `label`.
fn size_range(robot: &mut RobotTestRule<TestRenderer>, label: &str) -> (f32, f32) {
    let sizes = boxes(robot, |node| {
        let commands = node.node_data.modifier_slices().draw_commands();
        execute_draw_commands(commands, node.rect.size())
            .into_iter()
            .filter_map(|primitive| match primitive {
                DrawPrimitive::Text(text) if text.text.as_ref() == label => {
                    Some(text.style.font_size)
                }
                _ => None,
            })
            .collect()
    });
    assert!(!sizes.is_empty(), "no text {label}");
    sizes
        .into_iter()
        .fold((f32::MAX, 0.0), |(low, high), size| {
            (size.min(low), size.max(high))
        })
}

#[test]
fn the_lens_of_a_time_picker_alone_enlarges_its_rows() {
    let mut wheel = screen(3);
    assert_eq!(size_range(&mut wheel.robot, "Grape"), (21.0, 21.0));
    let mut time = create_headless_robot_test(360, 300, || {
        LiquidTheme(LiquidThemeSpec::default(), || {
            let state = rememberLiquidTimePickerState(10, 42, Some(true));
            LiquidTimePicker(state, Modifier::empty());
        });
    });
    time.wait_for_idle();
    assert_eq!(size_range(&mut time, "42"), (21.0, 23.5));
}

#[test]
fn a_drag_selects_the_option_the_wheel_rests_on() {
    let mut screen = screen(3);
    let bounds = screen.wheel().target_bounds();
    let x = bounds.x + bounds.width / 2.0;
    let middle = bounds.y + bounds.height / 2.0;
    // Up by two rows and a bit, slowly, with a rest before the
    // release.
    let shell = screen.robot.shell_mut();
    shell.set_cursor_at_time(x, middle, Some(0));
    shell.pointer_pressed_at_time(Some(0));
    for step in 1..=10_i64 {
        shell.set_cursor_at_time(x, middle - step as f32 * 7.0, Some(step * 30));
        shell.update();
    }
    shell.pointer_released_at_time(Some(800));
    screen.robot.wait_for_motion();
    assert_eq!(screen.selected.get(), 5);
    assert_eq!(screen.showing().as_deref(), Some("Mango"));
    assert_eq!(screen.reported.get(), 1, "one rest reports once");
}

// A finger goes up by 5.5 points in each frame for `steps` frames and lifts on
// the way, at 344 points a second. A free fling of it goes on by 167 points.
fn fling(screen: &mut Screen, steps: i64) {
    let bounds = screen.wheel().target_bounds();
    let x = bounds.x + bounds.width / 2.0;
    let middle = bounds.y + bounds.height / 2.0;
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let shell = screen.robot.shell_mut();
    shell.set_cursor_at_time(x, middle, Some(0));
    shell.pointer_pressed_at_time(Some(0));
    for step in 1..=steps {
        shell.set_cursor_at_time(x, middle - step as f32 * 5.5, Some(step * 16));
        shell.update();
    }
    shell.pointer_released_at_time(Some(steps * 16));
}

#[test]
fn a_fling_turns_the_wheel_by_every_row_that_it_passes() {
    let mut screen = screen(0);
    fling(&mut screen, 5);
    for _ in 0..30 {
        screen.robot.advance_time(16_666_667);
    }
    let halfway = screen.showing();
    screen.robot.wait_for_motion();
    // 27 points under the finger and 167 more are 6 rows.
    assert_eq!(screen.showing().as_deref(), Some("Orange"));
    assert_eq!(screen.reported.get(), 1, "one rest reports once");
    // A fling loses its speed by a rate of 2 a second.
    assert_eq!(halfway.as_deref(), Some("Lemon"));
}

#[test]
fn a_reader_adjusts_the_wheel() {
    let mut screen = screen(3);
    let node = screen.wheel().node_id;
    let tree = screen
        .robot
        .shell_mut()
        .semantics_tree()
        .expect("semantics");
    let set = cranpose_testing::robot_assertions::find_semantics_node(tree.root(), &|found| {
        found.node_id == node
    })
    .and_then(|found| found.details().set_progress.clone())
    .expect("the wheel takes a value");
    assert!(set.invoke(1.0));
    screen.robot.wait_for_motion();
    assert_eq!(screen.selected.get(), 1);
    assert_eq!(screen.showing().as_deref(), Some("Banana"));
}

#[test]
fn a_new_selection_from_the_caller_turns_the_wheel() {
    let mut screen = screen(3);
    screen.selected.set(6);
    screen.robot.wait_for_motion();
    assert_eq!(screen.showing().as_deref(), Some("Orange"));
    assert_eq!(
        screen.reported.get(),
        0,
        "the caller's own change is not reported back"
    );
}
