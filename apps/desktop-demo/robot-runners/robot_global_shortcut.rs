// A global shortcut the system holds for the app runs its callback as an
// event handler. Once the composition drops the shortcut, a press runs no
// callback, even in the turn of the event loop that dropped it, and the
// system holds the shortcut no longer.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use cranpose::{GlobalShortcut, KeyShortcut, RobotTimelineAction, RobotTimelineStep};
use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_testing::{find_in_semantics, find_text_exact};
use cranpose_ui::{Key, Modifier, Modifiers, Text, TextStyle};

use crate::{robot_exit, robot_launch, text_input_robot_helpers};

const PRESS: &str = "press";
const DROP: &str = "drop";
// What the press answers while the system does not hold the shortcut.
const NOT_HELD: &str = "holds no global shortcut";

fn shortcut() -> KeyShortcut {
    KeyShortcut::new(
        Key::K,
        Modifiers {
            ctrl: true,
            alt: true,
            shift: true,
            ..Modifiers::NONE
        },
    )
}

fn wait_for_text(robot: &cranpose::Robot, expected: &str) {
    let shown = text_input_robot_helpers::wait_for_in_semantics(robot, |robot| {
        find_in_semantics(robot, |element| find_text_exact(element, expected))
    });
    if shown.is_none() {
        robot_exit::fail(robot, &format!("the screen never showed {expected:?}"));
    }
}

// Presses the shortcut until the answer shows whether the system holds it
// for the app: the event loop hands the system the composition's shortcuts
// once a turn, and a robot command can follow a frame in the same turn.
fn press_until(robot: &cranpose::Robot, held: bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match robot.invoke_app_hook(PRESS, "") {
            Ok(_) if held => return true,
            Err(error) if !held && error.contains(NOT_HELD) => return true,
            Err(error) if !error.contains(NOT_HELD) => {
                robot_exit::fail(robot, &format!("the press failed: {error}"))
            }
            _ => {}
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn hook_step(name: &str) -> RobotTimelineStep {
    RobotTimelineStep {
        advance_ms: 0.0,
        actions: vec![RobotTimelineAction::InvokeAppHook {
            name: name.to_string(),
            argument: String::new(),
        }],
        capture: false,
    }
}

pub(crate) fn main() {
    env_logger::init();
    let held: Rc<Cell<Option<MutableState<bool>>>> = Rc::new(Cell::new(None));
    let held_for_hook = Rc::clone(&held);
    robot_launch::launch("Global Shortcut", 400, 200)
        .with_headless(false)
        .with_robot_app_hook(move |name, _| match name.as_str() {
            PRESS => cranpose::robot_press_global_shortcut(shortcut()).map(|()| None),
            DROP => match held_for_hook.get() {
                Some(held) => {
                    held.set(false);
                    Ok(None)
                }
                None => Err("the shortcut was never composed".to_string()),
            },
            _ => Err(format!("no app hook {name:?}")),
        })
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(60);
            wait_for_text(&robot, "pressed 0 times");
            for expected in ["pressed 1 times", "pressed 2 times"] {
                if !press_until(&robot, true) {
                    robot_exit::fail(&robot, "the system never held the shortcut for the app");
                }
                wait_for_text(&robot, expected);
            }
            println!("PASS: the global shortcut runs its callback");
            // Each step updates the composition after its hook, and the loop
            // runs no turn of its own between the two steps: the press can
            // still reach the system, and it must not reach the dropped
            // callback.
            match robot.capture_interaction_keyframes(1.0, &[hook_step(DROP), hook_step(PRESS)]) {
                Err(error) if !error.contains(NOT_HELD) => {
                    robot_exit::fail(&robot, &format!("the drop and press failed: {error}"))
                }
                _ => {}
            }
            if !press_until(&robot, false) {
                robot_exit::fail(&robot, "the system still held the dropped shortcut");
            }
            wait_for_text(&robot, "dropped after 2 times");
            println!("PASS: a dropped global shortcut is given back to the system");
            let _ = robot.exit();
        })
        .run(move || {
            let pressed = remember(|| mutableStateOf(0u32)).with(|state| *state);
            let shortcut_held = remember(|| mutableStateOf(true)).with(|state| *state);
            held.set(Some(shortcut_held));
            let label = if shortcut_held.get() {
                format!("pressed {} times", pressed.get())
            } else {
                format!("dropped after {} times", pressed.get())
            };
            Text(label, Modifier::empty(), TextStyle::default());
            if shortcut_held.get() {
                GlobalShortcut(shortcut(), move || pressed.set(pressed.get() + 1));
            }
        });
}
