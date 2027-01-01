// A window that leaves the composition lets go of its surface and its
// renderer: opening and closing a window three times leaves none behind.
//
// robot-class: parallel. Its clock only ends a wait.

use std::{
    process::ExitCode,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

use cranpose::{Robot, WindowConfig, WindowModifierExt, rememberWindowState};
use cranpose_core::{SideEffect, mutableStateOf, remember};
use cranpose_testing::{find_in_semantics, find_text_exact};
use cranpose_ui::{Box, BoxSpec, Button, ButtonSpec, Modifier, Text, TextStyle};

use crate::{robot_exit, robot_launch};

const CYCLES: u32 = 3;

// Set once the driver reaches its end: an app that ended by itself returns
// from its run without it.
static DRIVEN_TO_THE_END: AtomicBool = AtomicBool::new(false);
// The number of the last opening whose window presented a frame.
static OPENED: AtomicU32 = AtomicU32::new(0);
// Whether the composition declares the window.
static DECLARED: AtomicBool = AtomicBool::new(false);

fn wait_until(robot: &Robot, what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        if Instant::now() > deadline {
            robot_exit::fail(robot, what);
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn toggle(robot: &Robot) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let (x, y, width, height) = loop {
        if let Some(found) = find_in_semantics(robot, |element| find_text_exact(element, "Toggle"))
        {
            break found;
        }
        if Instant::now() > deadline {
            robot_exit::fail(robot, "the Toggle button never showed");
        }
        thread::sleep(Duration::from_millis(20));
    };
    if let Err(error) = robot.click(x + width / 2.0, y + height / 2.0) {
        robot_exit::fail(robot, &format!("clicking Toggle failed: {error}"));
    }
}

fn drive(robot: Robot) {
    robot_exit::arm_timeout(60);
    for opening in 1..=CYCLES {
        toggle(&robot);
        wait_until(&robot, "the window never came up", || {
            OPENED.load(Ordering::Relaxed) >= opening
        });
        toggle(&robot);
        wait_until(&robot, "the window never left the composition", || {
            !DECLARED.load(Ordering::Relaxed)
        });
        if let Err(error) = robot.wait_for_idle() {
            robot_exit::fail(&robot, &format!("the app ended: {error}"));
        }
    }
    let stats = match robot.get_runtime_leak_debug_stats() {
        Ok(stats) => stats,
        Err(error) => robot_exit::fail(&robot, &format!("no leak stats: {error}")),
    };
    if stats.window_surfaces != 0 {
        robot_exit::fail(
            &robot,
            &format!(
                "{} window surfaces stayed after {CYCLES} windows left the composition",
                stats.window_surfaces
            ),
        );
    }
    println!("PASS: {CYCLES} windows that left the composition left no surface behind");
    DRIVEN_TO_THE_END.store(true, Ordering::Relaxed);
    let _ = robot.exit();
}

#[cranpose_macros::composable]
fn WindowToggle() {
    let shown = remember(|| mutableStateOf(false)).with(|state| *state);
    let openings = remember(|| mutableStateOf(0u32)).with(|state| *state);
    let declared = shown.get();
    SideEffect(move || DECLARED.store(declared, Ordering::Relaxed));
    Button(
        Modifier::empty(),
        ButtonSpec::default(),
        move || {
            if !shown.get() {
                openings.set(openings.get() + 1);
            }
            shown.set(!shown.get());
        },
        || {
            Text("Toggle", Modifier::empty(), TextStyle::default());
        },
    );
    if declared {
        let state = rememberWindowState(240.0, 120.0);
        let presented = state.presented();
        let opening = openings.get();
        SideEffect(move || {
            if presented {
                OPENED.store(opening, Ordering::Relaxed);
            }
        });
        Box(
            Modifier::empty().window(WindowConfig::new_for_state("Released", state)),
            BoxSpec::default(),
            move || {
                Text(format!("opening {opening}"), Modifier::empty(), TextStyle::default());
            },
        );
    }
}

pub(crate) fn main() -> ExitCode {
    env_logger::init();
    robot_launch::launch("Window Release", 400, 200)
        .with_headless(false)
        .with_test_driver(drive)
        .try_run(|| WindowToggle())
        .expect("launch window release runner");
    if DRIVEN_TO_THE_END.load(Ordering::Relaxed) {
        ExitCode::SUCCESS
    } else {
        println!("FATAL: the app ended before its driver did");
        ExitCode::FAILURE
    }
}
