// A drag goes on when a window opens in the middle of it and takes the focus.
// The drag ends once: where the button goes up, or with a cancel when another
// program took the pointer and the release with it.

use std::{cell::Cell, rc::Rc, thread, time::Duration};

use cranpose::{Robot, WindowConfig, WindowFocus, WindowModifierExt};
use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_foundation::PointerEventKind;
use cranpose_ui::{Modifier, Point};

use crate::{
    drag_pad::{DragPad, drag_events, forget_events},
    robot_exit, robot_launch,
    system_pointer::SystemPointer,
};

const MAIN: &str = "Drag Main";
const NEW: &str = "Drag New Window";

const PRESSED_AT: Point = Point { x: 40.0, y: 40.0 };
const RELEASED_AT: Point = Point { x: 160.0, y: 120.0 };

// The kinds of events of the drag so far, without its moves.
fn steps() -> Vec<(&'static str, PointerEventKind, Point)> {
    drag_events()
        .into_iter()
        .filter(|(_, kind, _)| *kind != PointerEventKind::Move)
        .collect()
}

fn press(robot: &Robot, pointer: &mut SystemPointer) {
    forget_events();
    pointer.move_to(robot, PRESSED_AT.x, PRESSED_AT.y);
    pointer.press(robot);
    pointer.move_to(robot, 60.0, 50.0);
    thread::sleep(Duration::from_millis(200));
}

fn drive(robot: Robot) {
    robot_exit::arm_timeout(60);
    let mut pointer = SystemPointer::over(MAIN);

    press(&robot, &mut pointer);
    if let Err(error) = robot.invoke_app_hook("open", "") {
        robot_exit::fail(&robot, &format!("the hook failed: {error}"));
    }
    thread::sleep(Duration::from_millis(700));
    let focused = pointer.window_with_the_focus();
    if focused != NEW {
        robot_exit::fail(&robot, &format!("the focus stayed in {focused:?}"));
    }
    pointer.move_to(&robot, RELEASED_AT.x, RELEASED_AT.y);
    pointer.release(&robot);
    thread::sleep(Duration::from_millis(300));
    let seen = steps();
    println!("a window took the focus: {seen:?}");
    if seen
        != [
            (MAIN, PointerEventKind::Down, PRESSED_AT),
            (MAIN, PointerEventKind::Up, RELEASED_AT),
        ]
    {
        robot_exit::fail(&robot, "the drag ended early or late");
    }

    #[cfg(target_os = "windows")]
    {
        press(&robot, &mut pointer);
        pointer.give_to_another_program();
        pointer.release(&robot);
        thread::sleep(Duration::from_millis(1000));
        let ends: Vec<_> = steps().into_iter().map(|(_, kind, _)| kind).collect();
        println!("another program took the pointer: {ends:?}");
        if !matches!(
            ends[..],
            [
                PointerEventKind::Down,
                PointerEventKind::Up | PointerEventKind::Cancel
            ]
        ) {
            robot_exit::fail(&robot, "the drag did not end once");
        }
    }
    println!("PASS: a drag outlives the focus of its window and ends once");
    let _ = robot.exit();
}

pub(crate) fn main() {
    env_logger::init();
    let opened: Rc<Cell<Option<MutableState<bool>>>> = Rc::new(Cell::new(None));
    let opened_for_hook = Rc::clone(&opened);
    robot_launch::launch(MAIN, 400, 200)
        .with_headless(false)
        .with_robot_app_hook(move |_, _| {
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
            DragPad(MAIN, Modifier::empty());
            if shown.get() {
                DragPad(
                    NEW,
                    Modifier::empty().window(
                        WindowConfig::new(NEW, 200.0, 120.0)
                            .with_position(700.0, 500.0)
                            .with_focus(WindowFocus::Always),
                    ),
                );
            }
        });
}
