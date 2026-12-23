// The pointer and the keys of windows under a Wayland compositor. A drag goes
// on when a window opens in the middle of it and takes the focus. It ends once
// when the compositor takes the pointer. A global shortcut runs while a window
// of the app has the focus. with_wayland_compositor.sh starts this robot. The
// compositor passes on the pointer and the keys of the X server on which it
// shows itself.

use std::{cell::Cell, process::Command, rc::Rc, thread, time::Duration};

use cranpose::{GlobalShortcut, KeyShortcut, Robot, WindowConfig, WindowFocus, WindowModifierExt};
use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_foundation::PointerEventKind;
use cranpose_ui::{Key, Modifier, Modifiers, Point};

use crate::{
    drag_pad::{DragPad, PadEvent, a_pad_has_the_pointer, drag_steps, forget_events},
    key_pad::{KeyLog, KeyPad},
    robot_exit, robot_launch,
};

const MAIN: &str = "Wayland Main";
const NEW: &str = "Wayland New";

const PRESSED_AT: Point = Point { x: 140.0, y: 100.0 };
const DRAGGED_TO: Point = Point { x: 160.0, y: 110.0 };
const RELEASED_AT: Point = Point { x: 260.0, y: 180.0 };

// The app hooks: one opens the new window, one takes the logged keys.
const OPEN: &str = "open";
const KEYS: &str = "keys";

fn xdotool(args: &[&str]) {
    let display =
        std::env::var_os("COMPOSITOR_DISPLAY").expect("with_wayland_compositor.sh starts this");
    let status = Command::new("xdotool")
        .env("DISPLAY", display)
        .args(args)
        .status()
        .expect("xdotool runs");
    assert!(status.success(), "xdotool {args:?} failed");
}

// The compositor puts the first window in the corner of its own, which lies in
// the corner of the X server.
fn move_to(place: Point) {
    xdotool(&["mousemove", &place.x.to_string(), &place.y.to_string()]);
}

fn call(robot: &Robot, hook: &str) -> Option<String> {
    match robot.invoke_app_hook(hook, "") {
        Ok(answer) => answer,
        Err(error) => robot_exit::fail(robot, &format!("the hook {hook} failed: {error}")),
    }
}

// Tries for five seconds.
fn until(mut done: impl FnMut() -> bool) -> bool {
    (0..100).any(|_| {
        thread::sleep(Duration::from_millis(50));
        done()
    })
}

fn press(robot: &Robot) {
    forget_events();
    let mut x = PRESSED_AT.x;
    let has_pointer = until(|| {
        x += 1.0;
        move_to(Point { x, y: PRESSED_AT.y });
        a_pad_has_the_pointer()
    });
    if !has_pointer {
        robot_exit::fail(robot, "the window did not get the pointer");
    }
    move_to(PRESSED_AT);
    xdotool(&["mousedown", "1"]);
    move_to(DRAGGED_TO);
}

fn expect_drag(robot: &Robot, what: &str, expected: [PadEvent; 2]) {
    until(|| drag_steps().len() >= expected.len());
    // A second end would come now.
    thread::sleep(Duration::from_millis(400));
    let seen = drag_steps();
    println!("{what}: {seen:?}");
    if seen != expected {
        robot_exit::fail(robot, &format!("{what}: expected {expected:?}"));
    }
}

fn drive(robot: Robot) {
    robot_exit::arm_timeout(30);
    let down = (MAIN, PointerEventKind::Down, PRESSED_AT);
    let up = (MAIN, PointerEventKind::Up, RELEASED_AT);

    press(&robot);
    call(&robot, OPEN);
    let new_window_has_the_focus = until(|| {
        xdotool(&["key", "F8"]);
        call(&robot, KEYS).is_some_and(|keys| keys.contains(NEW))
    });
    if !new_window_has_the_focus {
        robot_exit::fail(&robot, "the new window did not get the focus");
    }
    move_to(RELEASED_AT);
    xdotool(&["mouseup", "1"]);
    expect_drag(&robot, "a window took the focus", [down, up]);

    press(&robot);
    xdotool(&["key", "F6"]);
    xdotool(&["mouseup", "1"]);
    let cancel = (MAIN, PointerEventKind::Cancel, DRAGGED_TO);
    expect_drag(&robot, "the compositor took the pointer", [down, cancel]);
    xdotool(&["key", "F7"]);

    press(&robot);
    move_to(RELEASED_AT);
    xdotool(&["mouseup", "1"]);
    expect_drag(&robot, "the next drag", [down, up]);

    call(&robot, KEYS);
    xdotool(&["key", "F9"]);
    xdotool(&["key", "F9"]);
    let mut keys = Vec::new();
    until(|| {
        keys.extend(call(&robot, KEYS).filter(|keys| !keys.is_empty()));
        keys.join(", ") == "ran, ran"
    });
    println!("F9 twice: {keys:?}");
    if keys.join(", ") != "ran, ran" {
        robot_exit::fail(&robot, "the shortcut did not run once a press");
    }
    println!("PASS: windows of a Wayland compositor keep their drags and their shortcuts");
    let _ = robot.exit();
}

pub(crate) fn main() {
    env_logger::init();
    let opened: Rc<Cell<Option<MutableState<bool>>>> = Rc::new(Cell::new(None));
    let opened_for_hook = Rc::clone(&opened);
    let log = KeyLog::default();
    let log_for_hook = Rc::clone(&log);
    robot_launch::launch(MAIN, 400, 200)
        .with_headless(false)
        .with_robot_app_hook(move |name, _| {
            if name == KEYS {
                return Ok(Some(log_for_hook.take().join(", ")));
            }
            opened_for_hook
                .get()
                .ok_or("no frame was composed")?
                .set(true);
            Ok(None)
        })
        .with_test_driver(drive)
        .run(move || {
            let shown = remember(|| mutableStateOf(false)).with(|state| *state);
            opened.set(Some(shown));
            let ran = Rc::clone(&log);
            GlobalShortcut(KeyShortcut::new(Key::F9, Modifiers::NONE), move || {
                ran.borrow_mut().push("ran".into());
            });
            KeyPad(MAIN, Rc::clone(&log), Modifier::empty(), || {
                DragPad(MAIN, Modifier::empty());
            });
            if shown.get() {
                KeyPad(
                    NEW,
                    Rc::clone(&log),
                    Modifier::empty().window(
                        WindowConfig::new(NEW, 200.0, 120.0).with_focus(WindowFocus::Always),
                    ),
                    || {},
                );
            }
        });
}
