// A drag that a window holds goes on when the platform gives the focus to
// another window of the app, as a window manager does when a window opens in
// the middle of the drag. Both kinds of window are checked: the primary one
// and one that the composition declares.

use std::{process::Command, sync::Mutex, thread, time::Duration};

use cranpose::{Robot, WindowConfig, WindowModifierExt};
use cranpose_foundation::PointerEventKind;
use cranpose_ui::{Box, BoxSpec, Modifier, PointerInputScope};

use crate::{
    robot_exit, robot_launch,
    text_showcase_external_helpers::{
        find_window_id, mouse_down_x11_button, mouse_up_x11_button, move_x11_mouse_in_window,
    },
};

const MAIN: &str = "Focus Loss Main";
const TOOL: &str = "Focus Loss Tool";

static EVENTS: Mutex<Vec<(&str, PointerEventKind)>> = Mutex::new(Vec::new());

fn focus(window: &str) {
    let status = Command::new("xdotool")
        .args(["windowfocus", "--sync", window])
        .status()
        .expect("xdotool windowfocus");
    assert!(status.success(), "xdotool windowfocus {window} failed");
    thread::sleep(Duration::from_millis(200));
}

fn drag_over_focus_loss(robot: &Robot, name: &str, window: &str, other: &str) {
    focus(window);
    move_x11_mouse_in_window(window, 40.0, 40.0);
    EVENTS.lock().expect("the events").clear();
    mouse_down_x11_button("1");
    move_x11_mouse_in_window(window, 60.0, 60.0);
    focus(other);
    move_x11_mouse_in_window(window, 120.0, 90.0);
    mouse_up_x11_button("1");
    thread::sleep(Duration::from_millis(300));

    let seen = EVENTS.lock().expect("the events").clone();
    let count = |kind| seen.iter().filter(|event| **event == (name, kind)).count();
    let (down, cancel, up) = (
        count(PointerEventKind::Down),
        count(PointerEventKind::Cancel),
        count(PointerEventKind::Up),
    );
    println!("{name}: down={down} cancel={cancel} up={up}");
    if (down, cancel, up) != (1, 0, 1) {
        robot_exit::fail(robot, &format!("{name} lost its drag: {seen:?}"));
    }
}

fn drive(robot: Robot) {
    robot_exit::arm_timeout(60);
    let main = find_window_id(MAIN);
    let tool = find_window_id(TOOL);
    drag_over_focus_loss(&robot, MAIN, &main, &tool);
    drag_over_focus_loss(&robot, TOOL, &tool, &main);
    println!("PASS: a held drag outlives the focus of its window");
    let _ = robot.exit();
}

#[cranpose_macros::composable]
fn DragPad(name: &'static str, modifier: Modifier) {
    Box(
        modifier
            .fill_max_size()
            .pointer_input((), move |scope: PointerInputScope| async move {
                scope
                    .await_pointer_event_scope(|events| async move {
                        loop {
                            let event = events.await_pointer_event().await;
                            EVENTS.lock().expect("the events").push((name, event.kind));
                        }
                    })
                    .await;
            }),
        BoxSpec::default(),
        || {},
    );
}

pub(crate) fn main() {
    env_logger::init();
    robot_launch::launch(MAIN, 400, 200)
        .with_headless(false)
        .with_test_driver(drive)
        .run(|| {
            DragPad(MAIN, Modifier::empty());
            DragPad(
                TOOL,
                Modifier::empty()
                    .window(WindowConfig::new(TOOL, 300.0, 200.0).with_position(600.0, 300.0)),
            );
        });
}
