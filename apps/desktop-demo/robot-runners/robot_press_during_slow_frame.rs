// A press that arrives while the app is busy with a frame starts where the
// button went down. The pointer moves on during that frame, so the app reads
// the press from its queue when the button is already somewhere else. The
// primary window, a window that the composition declares and one that opens
// in that very frame are checked.

use std::{cell::Cell, rc::Rc, thread, time::Duration};

use cranpose::{Robot, WindowConfig, WindowModifierExt};
use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_foundation::PointerEventKind;
use cranpose_ui::{Modifier, Point};

use crate::{
    drag_pad::{
        DragPad, SLOW_FRAME, drag_events, forget_events, hold_the_frame_if_asked, slow_next_frame,
    },
    robot_exit, robot_launch,
    text_showcase_external_helpers::{
        find_window_id, mouse_down_x11_button, mouse_up_x11_button, move_x11_mouse,
        move_x11_mouse_in_window,
    },
};

const MAIN: &str = "Slow Frame Main";
const TOOL: &str = "Slow Frame Tool";
const NEW: &str = "Slow Frame New";

const PRESSED_AT: Point = Point { x: 40.0, y: 40.0 };
const RELEASED_AT: Point = Point { x: 160.0, y: 120.0 };

// The app hook that starts the frame its argument names.
const HOLD: &str = "hold";
const OPEN: &str = "open";

#[derive(Clone, Copy)]
struct Frames {
    held: MutableState<u32>,
    new_window: MutableState<bool>,
}

// Drags in `window` while the frame that `hook` starts is held up.
fn check(robot: &Robot, name: &str, hook: &str, window: impl FnOnce() -> String) {
    forget_events();
    slow_next_frame();
    if let Err(error) = robot.invoke_app_hook(hook, "") {
        robot_exit::fail(robot, &format!("the hook {hook} failed: {error}"));
    }
    thread::sleep(Duration::from_millis(300));
    let window = window();
    for (x, y) in [(200.0, 150.0), (PRESSED_AT.x, PRESSED_AT.y)] {
        move_x11_mouse_in_window(&window, x, y);
    }
    mouse_down_x11_button("1");
    for (x, y) in [(60.0, 50.0), (120.0, 90.0)] {
        move_x11_mouse_in_window(&window, x, y);
    }
    thread::sleep(SLOW_FRAME);
    move_x11_mouse_in_window(&window, RELEASED_AT.x, RELEASED_AT.y);
    mouse_up_x11_button("1");
    thread::sleep(Duration::from_millis(300));

    let seen = drag_events();
    let ends: Vec<_> = seen
        .iter()
        .filter(|(_, kind, _)| *kind != PointerEventKind::Move)
        .copied()
        .collect();
    println!("{name}: {seen:?}");
    if ends
        != [
            (name, PointerEventKind::Down, PRESSED_AT),
            (name, PointerEventKind::Up, RELEASED_AT),
        ]
    {
        robot_exit::fail(robot, &format!("{name} moved or lost the press: {ends:?}"));
    }
}

fn drive(robot: Robot) {
    robot_exit::arm_timeout(60);
    let main = find_window_id(MAIN);
    let tool = find_window_id(TOOL);
    check(&robot, MAIN, HOLD, || main);
    check(&robot, TOOL, HOLD, || tool);
    move_x11_mouse(1270.0, 790.0);
    check(&robot, NEW, OPEN, || find_window_id(NEW));
    println!("PASS: a press during a slow frame starts where the button went down");
    let _ = robot.exit();
}

pub(crate) fn main() {
    env_logger::init();
    let frames: Rc<Cell<Option<Frames>>> = Rc::new(Cell::new(None));
    let frames_for_hook = Rc::clone(&frames);
    robot_launch::launch(MAIN, 400, 200)
        .with_headless(false)
        .with_robot_app_hook(move |name, _| {
            let frames = frames_for_hook.get().ok_or("no frame was composed")?;
            match name.as_str() {
                HOLD => frames.held.set(frames.held.get() + 1),
                OPEN => frames.new_window.set(true),
                _ => return Err(format!("no app hook {name:?}")),
            }
            Ok(None)
        })
        .with_test_driver(drive)
        .run(move || {
            let held = remember(|| mutableStateOf(0u32)).with(|state| *state);
            let new_window = remember(|| mutableStateOf(false)).with(|state| *state);
            frames.set(Some(Frames { held, new_window }));
            if held.get() > 0 && !new_window.get() {
                hold_the_frame_if_asked();
            }
            DragPad(MAIN, Modifier::empty());
            DragPad(
                TOOL,
                Modifier::empty()
                    .window(WindowConfig::new(TOOL, 300.0, 200.0).with_position(600.0, 300.0)),
            );
            if new_window.get() {
                DragPad(
                    NEW,
                    Modifier::empty()
                        .window(WindowConfig::new(NEW, 300.0, 200.0).with_position(100.0, 400.0))
                        // The window is up when its first frame draws.
                        .draw_behind(|_| hold_the_frame_if_asked()),
                );
            }
        });
}
