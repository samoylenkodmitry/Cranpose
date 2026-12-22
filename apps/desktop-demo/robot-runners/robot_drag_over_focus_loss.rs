// A drag that a window holds goes on when the platform gives the focus to
// another window of the app, as a window manager does when a window opens in
// the middle of the drag. A frame that takes longer than the rest of the drag
// does not cut it short either: the drag ends where the button went up. Both
// kinds of window are checked: the primary one and one that the composition
// declares.

use std::{
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use cranpose::{Robot, WindowConfig, WindowModifierExt};
use cranpose_foundation::PointerEventKind;
use cranpose_core::{mutableStateOf, remember};
use cranpose_ui::{Box, BoxSpec, Modifier, Point, PointerInputScope};

use crate::{
    robot_exit, robot_launch,
    text_showcase_external_helpers::{
        find_window_id, mouse_down_x11_button, mouse_up_x11_button, move_x11_mouse_in_window,
    },
};

const MAIN: &str = "Focus Loss Main";
const TOOL: &str = "Focus Loss Tool";

// How long the frame of a press takes where a check asks for a slow one.
const SLOW_FRAME: Duration = Duration::from_millis(1500);

static EVENTS: Mutex<Vec<(&str, PointerEventKind, Point)>> = Mutex::new(Vec::new());
static SLOW_NEXT_PRESS: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Frame {
    Quick,
    Slow,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Focus {
    Stays,
    Leaves,
}

fn focus(window: &str) {
    let status = Command::new("xdotool")
        .args(["windowfocus", "--sync", window])
        .status()
        .expect("xdotool windowfocus");
    assert!(status.success(), "xdotool windowfocus {window} failed");
    thread::sleep(Duration::from_millis(200));
}

fn check(robot: &Robot, name: &str, (window, other): (&str, &str), frame: Frame, moved: Focus) {
    focus(window);
    move_x11_mouse_in_window(window, 40.0, 40.0);
    thread::sleep(Duration::from_millis(100));
    EVENTS.lock().expect("the events").clear();
    SLOW_NEXT_PRESS.store(frame == Frame::Slow, Ordering::Relaxed);
    mouse_down_x11_button("1");
    thread::sleep(Duration::from_millis(100));
    move_x11_mouse_in_window(window, 60.0, 60.0);
    if moved == Focus::Leaves {
        focus(other);
    }
    move_x11_mouse_in_window(window, 120.0, 90.0);
    mouse_up_x11_button("1");
    thread::sleep(match frame {
        Frame::Quick => Duration::from_millis(300),
        Frame::Slow => SLOW_FRAME + Duration::from_millis(300),
    });

    let seen = EVENTS.lock().expect("the events").clone();
    let of = |kind| seen.iter().filter(move |event| (event.0, event.1) == (name, kind));
    let (down, cancel) = (
        of(PointerEventKind::Down).count(),
        of(PointerEventKind::Cancel).count(),
    );
    let ups: Vec<_> = of(PointerEventKind::Up).map(|event| event.2).collect();
    println!("{name}, frame {frame:?}, focus {moved:?}: down={down} cancel={cancel} up={ups:?}");
    let ended_where_it_went_up = matches!(ups[..], [up] if up.x > 100.0);
    if (down, cancel) != (1, 0) || !ended_where_it_went_up {
        robot_exit::fail(robot, &format!("{name} lost its drag: {seen:?}"));
    }
}

fn drive(robot: Robot) {
    robot_exit::arm_timeout(60);
    let main = find_window_id(MAIN);
    let tool = find_window_id(TOOL);
    for frame in [Frame::Quick, Frame::Slow] {
        for moved in [Focus::Leaves, Focus::Stays] {
            check(&robot, MAIN, (&main, &tool), frame, moved);
            check(&robot, TOOL, (&tool, &main), frame, moved);
        }
    }
    println!("PASS: a held drag outlives the focus of its window");
    let _ = robot.exit();
}

#[cranpose_macros::composable]
fn DragPad(name: &'static str, modifier: Modifier) {
    let presses = remember(|| mutableStateOf(0u32)).with(|state| *state);
    if presses.get() > 0 && SLOW_NEXT_PRESS.swap(false, Ordering::Relaxed) {
        thread::sleep(SLOW_FRAME);
    }
    Box(
        modifier
            .fill_max_size()
            .pointer_input((), move |scope: PointerInputScope| async move {
                scope
                    .await_pointer_event_scope(|events| async move {
                        loop {
                            let event = events.await_pointer_event().await;
                            EVENTS.lock().expect("the events").push((
                                name,
                                event.kind,
                                event.position,
                            ));
                            if event.kind == PointerEventKind::Down {
                                presses.set(presses.get() + 1);
                            }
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
