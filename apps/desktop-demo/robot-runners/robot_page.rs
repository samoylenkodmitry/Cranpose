// What a person does on a page of the demo and sees there. A page that shows
// nothing by the name ends the robot as failed.

use std::time::Duration;

use cranpose::{Robot, SemanticElement};
use cranpose_testing::{find_button_in_semantics, find_in_semantics, find_text_exact};

use crate::robot_exit;

pub(crate) type Bounds = (f32, f32, f32, f32);

// The looks at a page before what it does not show counts as missing, and the
// time between two of them: 10 seconds, far past what a loaded host takes.
const LOOKS: usize = 200;
const BETWEEN_LOOKS: Duration = Duration::from_millis(50);

pub(crate) fn center((x, y, width, height): Bounds) -> (f32, f32) {
    (x + width * 0.5, y + height * 0.5)
}

fn look_until<T>(robot: &Robot, mut found: impl FnMut() -> Option<T>) -> Option<T> {
    (0..LOOKS).find_map(|look| {
        if look > 0 {
            let _ = robot.wait_for_idle();
            std::thread::sleep(BETWEEN_LOOKS);
        }
        found()
    })
}

fn text_bounds(robot: &Robot, text: &str) -> Option<Bounds> {
    find_in_semantics(robot, |element| find_text_exact(element, text))
}

// Clicks the button that says `name`.
pub(crate) fn press(robot: &Robot, name: &str) {
    let Some(button) = look_until(robot, || find_button_in_semantics(robot, name)) else {
        robot_exit::fail(robot, &format!("the page has no button {name:?}"));
    };
    click(robot, center(button));
    println!("  pressed {name:?}");
}

pub(crate) fn click(robot: &Robot, (x, y): (f32, f32)) {
    if let Err(err) = robot.click(x, y) {
        robot_exit::fail(robot, &format!("click at ({x}, {y}): {err}"));
    }
}

// Where the page shows `text`, and nothing else beside it in that element.
pub(crate) fn see(robot: &Robot, text: &str) -> Bounds {
    match look_until(robot, || text_bounds(robot, text)) {
        Some(bounds) => {
            println!("  ✓ {text:?}");
            bounds
        }
        None => robot_exit::fail(robot, &format!("the page does not show {text:?}")),
    }
}

pub(crate) fn see_no_more(robot: &Robot, text: &str) {
    if look_until(robot, || text_bounds(robot, text).is_none().then_some(())).is_none() {
        robot_exit::fail(robot, &format!("the page still shows {text:?}"));
    }
    println!("  ✓ no {text:?}");
}

// Where the page's text fields are, from the top.
pub(crate) fn text_fields(robot: &Robot) -> Vec<Bounds> {
    fn collect(element: &SemanticElement, fields: &mut Vec<Bounds>) {
        if element.editable_text {
            let bounds = &element.bounds;
            fields.push((bounds.x, bounds.y, bounds.width, bounds.height));
        }
        for child in &element.children {
            collect(child, fields);
        }
    }
    let mut fields = Vec::new();
    match robot.get_semantics() {
        Ok(roots) => roots.iter().for_each(|root| collect(root, &mut fields)),
        Err(err) => robot_exit::fail(robot, &format!("read the page: {err}")),
    }
    fields.sort_by(|a, b| a.1.total_cmp(&b.1));
    fields
}

pub(crate) fn type_text(robot: &Robot, text: &str) {
    if let Err(err) = robot.type_text(text) {
        robot_exit::fail(robot, &format!("type {text:?}: {err}"));
    }
    println!("  typed {text:?}");
}

// Ends a robot whose checks all held.
pub(crate) fn pass(robot: &Robot, what: &str) {
    println!("✓ PASS: {what}");
    if let Err(err) = robot.exit() {
        robot_exit::fail(robot, &format!("close the app: {err}"));
    }
}
