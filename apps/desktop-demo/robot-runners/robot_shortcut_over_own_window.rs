// A global shortcut without a modifier runs once for each press, whichever
// window of the app is active: when the system takes the key for the shortcut
// and when a window gets the key instead. A window gets every other key.

use std::{cell::RefCell, rc::Rc, thread, time::Duration};

use cranpose::{GlobalShortcut, KeyShortcut, Robot, WindowConfig, WindowLevel, WindowModifierExt};
use cranpose_core::{DisposableEffect, DisposableEffectResult, remember};
use cranpose_ui::{
    Box, BoxSpec, FocusRequester, Key, KeyEventType, Modifier, Modifiers, composable,
};

use crate::{robot_exit, robot_launch};

const MAIN: &str = "Shortcut Main";
const PINNED: &str = "Shortcut Pinned";

type Log = Rc<RefCell<Vec<String>>>;

// Takes the focus of its window and logs the keys that the window gets.
#[composable(no_skip)]
fn KeyPad(name: &'static str, log: Log, modifier: Modifier) {
    let focus = remember(FocusRequester::new).with(Clone::clone);
    let asked = focus.clone();
    DisposableEffect((), move |_| {
        asked.request_focus().expect("the pad takes the focus");
        DisposableEffectResult::default()
    });
    Box(
        modifier
            .fill_max_size()
            .on_key_event(move |event| {
                if event.type_() == KeyEventType::KeyDown {
                    log.borrow_mut().push(format!("{name}: {:?}", event.key()));
                }
                true
            })
            .focus_requester(&focus)
            .focusable(),
        BoxSpec::default(),
        || {},
    );
}

fn expect_log(robot: &Robot, keys: &str, expected: &[String]) {
    thread::sleep(Duration::from_millis(500));
    let seen = robot.invoke_app_hook("log", "");
    println!("{keys}: {seen:?}");
    if seen != Ok(Some(expected.join(", "))) {
        robot_exit::fail(robot, &format!("{keys}: expected {expected:?}"));
    }
}

#[cfg(target_os = "linux")]
fn press_on_the_keyboard(robot: &Robot) {
    use crate::text_showcase_external_helpers::{find_window_id, give_x11_focus};

    give_x11_focus(&find_window_id(PINNED));
    for key in ["F9", "F8", "F9"] {
        let status = std::process::Command::new("xdotool")
            .args(["key", key])
            .status()
            .expect("xdotool runs");
        assert!(status.success(), "xdotool key {key} failed");
    }
    expect_log(
        robot,
        "keys of the keyboard",
        &["ran".into(), "ran".into(), format!("{PINNED}: F8")],
    );
}

fn drive(robot: Robot) {
    robot_exit::arm_timeout(60);
    robot
        .wait_for_idle()
        .expect("the windows present their first frame");
    #[cfg(target_os = "linux")]
    press_on_the_keyboard(&robot);
    for key in ["F9", "F8", "F9"] {
        robot.send_key(key).expect("the window gets the key");
    }
    expect_log(
        &robot,
        "keys that a window got",
        &["ran".into(), "ran".into(), format!("{MAIN}: F8")],
    );
    println!("PASS: a global shortcut runs once a press over a window of the app");
    let _ = robot.exit();
}

pub(crate) fn main() {
    env_logger::init();
    let log = Log::default();
    let log_for_hook = Rc::clone(&log);
    robot_launch::launch(MAIN, 200, 100)
        .with_headless(false)
        .with_robot_app_hook(move |_, _| {
            let mut log = log_for_hook.take();
            log.sort_by_key(|entry| entry != "ran");
            Ok(Some(log.join(", ")))
        })
        .with_test_driver(drive)
        .run(move || {
            let ran = Rc::clone(&log);
            GlobalShortcut(KeyShortcut::new(Key::F9, Modifiers::NONE), move || {
                ran.borrow_mut().push("ran".into());
            });
            KeyPad(MAIN, Rc::clone(&log), Modifier::empty());
            KeyPad(
                PINNED,
                Rc::clone(&log),
                Modifier::empty().window(
                    WindowConfig::borderless(PINNED, 200.0, 100.0)
                        .with_position(300.0, 300.0)
                        .with_level(WindowLevel::AlwaysOnTop),
                ),
            );
        });
}
