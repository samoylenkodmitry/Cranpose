// An application without a Dock icon keeps running with no window left to
// show: closing its only window from the tray menu leaves it running, and the
// tray menu opens the window again. A regular application ends there.

use std::{
    process::ExitCode,
    sync::atomic::{AtomicBool, Ordering},
};

use cranpose::{
    ApplicationPresence, MenuEntry, MenuItem, Tray, TraySpec, WindowConfig, WindowModifierExt,
};
use cranpose_core::{mutableStateOf, remember};
use cranpose_testing::{find_in_semantics, find_text_exact};
use cranpose_ui::{Box, BoxSpec, ImageBitmap, Modifier, Text, TextStyle};

use crate::{robot_exit, robot_launch, text_input_robot_helpers};

// Set once the driver reaches its end: an app that ended by itself returns
// from its run without it.
static DRIVEN_TO_THE_END: AtomicBool = AtomicBool::new(false);

fn choose(robot: &cranpose::Robot, label: &str) {
    if let Err(error) = robot.choose_tray_menu_item(&[label]) {
        robot_exit::fail(robot, &format!("choosing {label:?} failed: {error}"));
    }
}

fn wait_for_text(robot: &cranpose::Robot, expected: &str) {
    let shown = text_input_robot_helpers::wait_for_in_semantics(robot, |robot| {
        find_in_semantics(robot, |element| find_text_exact(element, expected))
    });
    if shown.is_none() {
        robot_exit::fail(robot, &format!("the screen never showed {expected:?}"));
    }
}

pub(crate) fn main() -> ExitCode {
    env_logger::init();
    robot_launch::launch("Application Presence", 400, 200)
        .with_headless(false)
        .with_presence(ApplicationPresence::Accessory)
        .with_test_driver(|robot| {
            robot_exit::arm_timeout(60);
            wait_for_text(&robot, "shown 0 times");
            choose(&robot, "Hide");
            if let Err(error) = robot.wait_for_idle() {
                robot_exit::fail(&robot, &format!("the app ended with no window: {error}"));
            }
            if find_in_semantics(&robot, |element| find_text_exact(element, "shown 0 times"))
                .is_some()
            {
                robot_exit::fail(&robot, "the window stayed after Hide");
            }
            println!("PASS: the app runs on with no window left to show");
            choose(&robot, "Show");
            wait_for_text(&robot, "shown 1 times");
            println!("PASS: the tray menu opens the window again");
            DRIVEN_TO_THE_END.store(true, Ordering::Relaxed);
            let _ = robot.exit();
        })
        .try_run(|| {
            let shown = remember(|| mutableStateOf(true)).with(|state| *state);
            let times = remember(|| mutableStateOf(0u32)).with(|state| *state);
            if shown.get() {
                Box(
                    Modifier::empty().window(WindowConfig::new("Presence", 300.0, 120.0)),
                    BoxSpec::default(),
                    move || {
                        Text(
                            format!("shown {} times", times.get()),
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
