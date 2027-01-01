// An application without a Dock icon keeps running with no window left to
// show: closing its only window from the tray menu leaves it running, and the
// tray menu opens the window again. A regular application ends there.
//
// robot-class: parallel. Its clock only ends a wait.

use std::{
    process::ExitCode,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

use cranpose::{
    ApplicationPresence, MenuEntry, MenuItem, Tray, TraySpec, WindowConfig, WindowModifierExt,
    rememberWindowState,
};
use cranpose_core::{SideEffect, mutableStateOf, remember};
use cranpose_ui::{Box, BoxSpec, ImageBitmap, Modifier, Text, TextStyle};

use crate::{robot_exit, robot_launch};

// Set once the driver reaches its end: an app that ended by itself returns
// from its run without it.
static DRIVEN_TO_THE_END: AtomicBool = AtomicBool::new(false);
// How many times the window has presented a frame after being opened.
static OPENED: AtomicU32 = AtomicU32::new(0);
// Whether the composition declares the window.
static DECLARED: AtomicBool = AtomicBool::new(false);

fn choose(robot: &cranpose::Robot, label: &str) {
    if let Err(error) = robot.choose_tray_menu_item(&[label]) {
        robot_exit::fail(robot, &format!("choosing {label:?} failed: {error}"));
    }
}

fn wait_until_opened(robot: &cranpose::Robot, times: u32) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while OPENED.load(Ordering::Relaxed) < times {
        if Instant::now() > deadline {
            robot_exit::fail(robot, &format!("the window never came up {times} times"));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn main() -> ExitCode {
    env_logger::init();
    robot_launch::launch("Application Presence", 400, 200)
        .with_headless(false)
        .with_presence(ApplicationPresence::Accessory)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(60);
            wait_until_opened(&robot, 1);
            choose(&robot, "Hide");
            let deadline = Instant::now() + Duration::from_secs(20);
            while DECLARED.load(Ordering::Relaxed) {
                if Instant::now() > deadline {
                    robot_exit::fail(&robot, "Hide never took the window away");
                }
                thread::sleep(Duration::from_millis(20));
            }
            for _ in 0..3 {
                if let Err(error) = robot.wait_for_idle() {
                    robot_exit::fail(&robot, &format!("the app ended with no window: {error}"));
                }
            }
            println!("PASS: the app runs on with no window left to show");
            choose(&robot, "Show");
            wait_until_opened(&robot, 2);
            println!("PASS: the tray menu opens the window again");
            DRIVEN_TO_THE_END.store(true, Ordering::Relaxed);
            let _ = robot.exit();
        })
        .try_run(|| {
            let shown = remember(|| mutableStateOf(true)).with(|state| *state);
            let times = remember(|| mutableStateOf(1u32)).with(|state| *state);
            let declared = shown.get();
            SideEffect(move || DECLARED.store(declared, Ordering::Relaxed));
            if declared {
                let state = rememberWindowState(300.0, 120.0);
                let presented = state.presented();
                let opened = times.get();
                SideEffect(move || {
                    if presented {
                        OPENED.store(opened, Ordering::Relaxed);
                    }
                });
                Box(
                    Modifier::empty().window(WindowConfig::new_for_state("Presence", state)),
                    BoxSpec::default(),
                    move || {
                        Text(
                            format!("opened {opened} times"),
                            Modifier::empty(),
                            TextStyle::default(),
                        );
                    },
                );
            }
            match ImageBitmap::from_rgba8(2, 2, vec![255; 16]) {
                Ok(icon) => Tray(TraySpec::new(icon, "Application Presence").menu(vec![
                    MenuEntry::Item(MenuItem::new("Hide", move || shown.set(false))),
                    MenuEntry::Item(MenuItem::new("Show", move || {
                        times.set(times.get() + 1);
                        shown.set(true);
                    })),
                ])),
                Err(error) => log::warn!("the tray icon is unusable: {error}"),
            }
        })
        .expect("launch application presence runner");
    if DRIVEN_TO_THE_END.load(Ordering::Relaxed) {
        ExitCode::SUCCESS
    } else {
        println!("FATAL: the app ended before its driver did");
        ExitCode::FAILURE
    }
}
