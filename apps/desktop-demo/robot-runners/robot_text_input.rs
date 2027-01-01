// The text page: its buttons and the keyboard change the fields, the labels
// follow, and the focus goes where the pointer presses.

use std::time::Duration;

use cranpose::Robot;
use desktop_app::app;

use crate::{
    robot_exit, robot_launch,
    robot_page::{center, click, pass, press, see, text_fields, type_text},
};

// Longer than one blink of the cursor.
const BLINK: Duration = Duration::from_millis(1500);
const DRAG_MOVES: usize = 10;

pub(crate) fn main() {
    env_logger::init();
    println!("=== Robot Text Input Test ===");

    robot_launch::launch("Robot Text Input Test", 900, 700)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(110);
            press(&robot, "Text Input");
            see(&robot, "Text Input Demo");
            see(&robot, "Current value: \"Type here...\"");

            buttons_change_the_text(&robot);
            typing_follows_the_focus(&robot);
            the_focus_outlasts_a_blink(&robot);
            typing_replaces_a_drag_selection(&robot);
            pass(&robot, "the text fields take buttons, keys and drags");
        })
        .run(|| app::combined_app_with_initial_tab(Some(app::DemoTab::Counter)));
}

fn buttons_change_the_text(robot: &Robot) {
    press(robot, "Add !");
    see(robot, "Current value: \"Type here...!\"");
    press(robot, "Clear");
    see(robot, "Current value: \"\"");
    press(robot, "Add !");
    press(robot, "Add !");
    see(robot, "Current value: \"!!\"");
    press(robot, "Copy");
    see(robot, "Field 2 value: \"!!\"");
}

// The first field and the second one, from the top.
fn two_fields(robot: &Robot) -> [(f32, f32, f32, f32); 2] {
    match text_fields(robot)[..] {
        [first, second, ..] => [first, second],
        ref fields => robot_exit::fail(robot, &format!("the page has the fields {fields:?}")),
    }
}

fn typing_follows_the_focus(robot: &Robot) {
    let [first, second] = two_fields(robot);
    // Past the text, so the cursor comes to its end.
    let (x, y) = center(first);
    click(robot, (x + first.2 * 0.4, y));
    type_text(robot, "abc");
    see(robot, "Current value: \"!!abc\"");
    see(robot, "Field 2 value: \"!!\"");

    let (x, y) = center(second);
    click(robot, (x + second.2 * 0.4, y));
    type_text(robot, "Y");
    see(robot, "Field 2 value: \"!!Y\"");
    see(robot, "Current value: \"!!abc\"");
}

fn require_focus(robot: &Robot, when: &str) {
    match robot.has_focused_text_field() {
        Ok(true) => println!("  ✓ a field has the focus {when}"),
        answer => robot_exit::fail(robot, &format!("no field has the focus {when}: {answer:?}")),
    }
}

fn the_focus_outlasts_a_blink(robot: &Robot) {
    require_focus(robot, "after a press");
    std::thread::sleep(BLINK);
    require_focus(robot, "after a blink of its cursor");
}

// A drag over the whole text selects it, so what is typed takes its place.
fn typing_replaces_a_drag_selection(robot: &Robot) {
    let [(x, y, width, height), _] = two_fields(robot);
    let (start, end, middle) = (x + width - 10.0, x + 2.0, y + height * 0.5);
    let drag = || {
        robot.mouse_move(start, middle)?;
        robot.mouse_down()?;
        for step in 1..=DRAG_MOVES {
            let along = step as f32 / DRAG_MOVES as f32;
            robot.mouse_move(start + (end - start) * along, middle)?;
        }
        require_focus(robot, "during a drag");
        robot.mouse_up()
    };
    if let Err(err) = drag() {
        robot_exit::fail(robot, &format!("drag over the first field: {err}"));
    }
    type_text(robot, "Z");
    see(robot, "Current value: \"Z\"");
    press(robot, "Add !");
    see(robot, "Current value: \"Z!\"");
}
