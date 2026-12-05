// A global shortcut the system holds for the app runs its callback as an
// event handler; once the composition drops the shortcut, the system holds it
// no longer.

use cranpose::{GlobalShortcut, KeyShortcut, MenuEntry, MenuItem, Tray, TraySpec};
use cranpose_core::{mutableStateOf, remember};
use cranpose_testing::{find_in_semantics, find_text_exact};
use cranpose_ui::{ImageBitmap, Key, Modifier, Modifiers, Text, TextStyle};

use crate::{robot_exit, robot_launch, text_input_robot_helpers};

const PRESS: &str = "press";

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

pub(crate) fn main() {
    env_logger::init();
    robot_launch::launch("Global Shortcut", 400, 200)
        .with_headless(false)
        .with_robot_app_hook(|name, _| match name.as_str() {
            PRESS => cranpose::robot_press_global_shortcut(shortcut()).map(|()| None),
            _ => Err(format!("no app hook {name:?}")),
        })
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(60);
            wait_for_text(&robot, "pressed 0 times");
            for expected in ["pressed 1 times", "pressed 2 times"] {
                if let Err(error) = robot.invoke_app_hook(PRESS, "") {
                    robot_exit::fail(&robot, &format!("the shortcut did not reach the app: {error}"));
                }
                wait_for_text(&robot, expected);
            }
            println!("PASS: the global shortcut runs its callback");
            if let Err(error) = robot.choose_tray_menu_item(&["Drop"]) {
                robot_exit::fail(&robot, &format!("choosing Drop failed: {error}"));
            }
            wait_for_text(&robot, "dropped after 2 times");
            if robot.invoke_app_hook(PRESS, "").is_ok() {
                robot_exit::fail(&robot, "the system still held the dropped shortcut");
            }
            println!("PASS: a dropped global shortcut is given back to the system");
            let _ = robot.exit();
        })
        .run(|| {
            let pressed = remember(|| mutableStateOf(0u32)).with(|state| *state);
            let held = remember(|| mutableStateOf(true)).with(|state| *state);
            let label = if held.get() {
                format!("pressed {} times", pressed.get())
            } else {
                format!("dropped after {} times", pressed.get())
            };
            Text(label, Modifier::empty(), TextStyle::default());
            if held.get() {
                GlobalShortcut(shortcut(), move || pressed.set(pressed.get() + 1));
            }
            match ImageBitmap::from_rgba8(2, 2, vec![255; 16]) {
                Ok(icon) => Tray(TraySpec::new(icon, "Global Shortcut").menu(vec![
                    MenuEntry::Item(MenuItem::new("Drop", move || held.set(false))),
                ])),
                Err(error) => log::warn!("the tray icon is unusable: {error}"),
            }
        });
}
