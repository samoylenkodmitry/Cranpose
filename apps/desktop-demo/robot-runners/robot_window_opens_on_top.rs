// The place and the focus that a window gets from an X11 window manager as it
// opens. The app holds the focus in one of its `AlwaysOnTop` windows. An
// `Overlay` window that opens then goes above it. It leaves the focus there
// unless its policy asks for it. A window that is hidden and shown again keeps
// its level. The robot needs a window manager on its X server.

use std::{cell::Cell, process::Command, rc::Rc, thread, time::Duration};

use cranpose::{Robot, WindowConfig, WindowFocus, WindowLevel, WindowModifierExt};
use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_ui::{Box, BoxSpec, Modifier};

use crate::{
    robot_exit, robot_launch,
    text_showcase_external_helpers::{find_window_id, focus_x11_window, focused_x11_window_name},
};

const MAIN: &str = "On Top Main";
const PINNED: [&str; 2] = ["On Top Pinned One", "On Top Pinned Two"];
const OVERLAYS: [&str; 2] = ["On Top Overlay One", "On Top Overlay Two"];
const TOOL: &str = "On Top Tool";
const DIALOG: &str = "On Top Dialog";

#[derive(Clone, Copy, PartialEq)]
struct Shown {
    overlays: bool,
    pinned: bool,
    tool: bool,
    dialog: bool,
}

const AT_FIRST: Shown = Shown {
    overlays: false,
    pinned: true,
    tool: false,
    dialog: false,
};

fn output(program: &str, args: &[&str]) -> String {
    let output = Command::new(program)
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("{program}: {error}"));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

// The windows of the app from the lowest to the highest.
fn stacking() -> Vec<String> {
    let list = output("xprop", &["-root", "_NET_CLIENT_LIST_STACKING"]);
    let (_, ids) = list.split_once('#').unwrap_or_default();
    ids.split(',')
        .map(|id| output("xdotool", &["getwindowname", id.trim()]).trim().to_owned())
        .collect()
}

struct Check {
    robot: Robot,
}

impl Check {
    fn show(&self, shown: Shown) {
        let flags = [shown.overlays, shown.pinned, shown.tool, shown.dialog]
            .map(|flag| if flag { '1' } else { '0' });
        if let Err(error) = self
            .robot
            .invoke_app_hook("show", &String::from_iter(flags))
        {
            robot_exit::fail(&self.robot, &format!("the hook failed: {error}"));
        }
        thread::sleep(Duration::from_millis(700));
    }

    fn expect(&self, when: &str, top: &[&str], focus: &str) {
        let (stacking, focused) = (stacking(), focused_x11_window_name());
        println!("{when}: {stacking:?}, focus {focused:?}");
        if !stacking.ends_with(&top.iter().map(|&name| name.to_owned()).collect::<Vec<_>>())
            || focused != focus
        {
            robot_exit::fail(
                &self.robot,
                &format!("{when}: expected {top:?} on top and the focus in {focus:?}"),
            );
        }
    }
}

fn drive(robot: Robot) {
    robot_exit::arm_timeout(60);
    let check = Check { robot };
    let _ = PINNED.map(find_window_id);
    focus_x11_window(&find_window_id(PINNED[1]));
    check.expect("two pinned windows", &PINNED, PINNED[1]);

    let overlays_up = Shown {
        overlays: true,
        ..AT_FIRST
    };
    let all = [PINNED[0], PINNED[1], OVERLAYS[0], OVERLAYS[1]];
    check.show(overlays_up);
    check.expect("the overlays open", &all, PINNED[1]);

    check.show(Shown {
        tool: true,
        ..overlays_up
    });
    check.expect("a normal window opens", &all, PINNED[1]);

    check.show(Shown {
        pinned: false,
        ..AT_FIRST
    });
    check.show(AT_FIRST);
    focus_x11_window(&find_window_id(MAIN));
    check.expect("the pinned windows show again", &PINNED, MAIN);

    check.show(Shown {
        dialog: true,
        ..AT_FIRST
    });
    check.expect("a window that wants the focus opens", &PINNED, DIALOG);
    println!("PASS: a window opens at its level and takes only the focus that it wants");
    let _ = check.robot.exit();
}

#[cranpose_macros::composable]
fn Sheet(config: WindowConfig) {
    Box(
        Modifier::empty().window(config).fill_max_size(),
        BoxSpec::default(),
        || {},
    );
}

pub(crate) fn main() {
    env_logger::init();
    let state: Rc<Cell<Option<MutableState<Shown>>>> = Rc::new(Cell::new(None));
    let state_for_hook = Rc::clone(&state);
    robot_launch::launch(MAIN, 300, 200)
        .with_headless(false)
        .with_robot_app_hook(move |_, flags| {
            let state = state_for_hook.get().ok_or("no frame was composed")?;
            let mut flags = flags.chars().map(|flag| flag == '1');
            let mut next = || flags.next().unwrap_or_default();
            state.set(Shown {
                overlays: next(),
                pinned: next(),
                tool: next(),
                dialog: next(),
            });
            Ok(None)
        })
        .with_test_driver(drive)
        .run(move || {
            let shown = remember(|| mutableStateOf(AT_FIRST)).with(|state| *state);
            state.set(Some(shown));
            let shown = shown.get();
            // An app without content of its own hides its main window.
            Box(Modifier::empty().fill_max_size(), BoxSpec::default(), || {});
            for (index, name) in PINNED.into_iter().enumerate() {
                Sheet(
                    WindowConfig::new(name, 260.0, 160.0)
                        .with_position(200.0 + 120.0 * index as f32, 200.0)
                        .with_level(WindowLevel::AlwaysOnTop)
                        .with_visible(shown.pinned),
                );
            }
            if shown.overlays {
                for (index, name) in OVERLAYS.into_iter().enumerate() {
                    Sheet(
                        WindowConfig::new(name, 640.0, 700.0)
                            .with_position(640.0 * index as f32, 40.0)
                            .with_level(WindowLevel::Overlay)
                            .with_focus(WindowFocus::Never),
                    );
                }
            }
            if shown.tool {
                Sheet(WindowConfig::new(TOOL, 200.0, 120.0).with_position(700.0, 500.0));
            }
            if shown.dialog {
                Sheet(
                    WindowConfig::new(DIALOG, 200.0, 120.0)
                        .with_position(700.0, 300.0)
                        .with_focus(WindowFocus::Always),
                );
            }
        });
}
