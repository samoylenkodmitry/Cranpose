// The app opens another GPU device when its device is lost: frames reach
// the screen again, `gpu_context()` survives an unmounted first read inside
// `remember` and publishes replacements, native-window-only apps start the
// recovery count again once a device drew for five seconds and recover when
// first-frame or resize draws see an invalid device, and a fourth loss in a row
// ends the app with `LaunchError::GpuDeviceLost`, though each device drew.
//
// robot-class: parallel. Its clock only ends a wait.

use std::{
    cell::RefCell,
    process::Command,
    rc::Rc,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use cranpose::{
    gpu_context, rememberWindowState, GpuContext, LaunchError, Robot, WindowConfig,
    WindowModifierExt, WindowState,
};
use cranpose_core::{mutableStateOf, remember, MutableState};
use cranpose_testing::{find_in_semantics, find_text};
use cranpose_ui::{
    composable, Box, BoxSpec, Color, Column, ColumnSpec, Modifier, Size, Text, TextStyle,
};

use crate::{robot_exit, robot_launch, robot_pixels, text_input_robot_helpers};

const RED: [u8; 4] = [220, 40, 40, 255];
const NATIVE_ONLY_ENV: &str = "CRANPOSE_GPU_LOSS_NATIVE_ONLY";
const INITIAL_LOSS_ENV: &str = "CRANPOSE_GPU_LOSS_INITIAL";
const WITHHOLD_CALLBACK_ARG: &str = "--cranpose_withhold_gpu_loss_callback";
const LOSE_INITIAL_ARG: &str = "--cranpose_lose_initial_gpu_device";
const HOOK_CLEAR_PRESENTED: &str = "clear_presented";
const HOOK_CHECK_PRESENTED: &str = "check_presented";
const HOOK_DESTROY_IDLE: &str = "destroy_idle";
const HOOK_RESIZE_ONLY: &str = "resize_only";
const HOOK_OPEN_EXTRA: &str = "open_extra";

#[derive(Default, PartialEq)]
struct DeviceTracker {
    last: Option<GpuContext>,
    seen: u32,
}

impl DeviceTracker {
    fn note(&mut self, current: Option<GpuContext>) -> u32 {
        if let Some(ctx) = current {
            if self.last.as_ref() != Some(&ctx) {
                self.last = Some(ctx);
                self.seen += 1;
            }
        }
        self.seen
    }
}

fn red_box_shows(robot: &Robot) -> bool {
    if let Err(error) = robot.wait_for_idle() {
        eprintln!("FAIL: wait_for_idle failed before screenshot: {error}");
        return false;
    }
    robot.screenshot().is_ok_and(|shot| {
        robot_pixels::color_close(robot_pixels::pixel_at_logical(&shot, 50.0, 30.0), RED, 8)
    })
}

fn wait_for_label(robot: &Robot, label: &str) -> bool {
    let expected = label.to_string();
    text_input_robot_helpers::wait_for_in_semantics(robot, |robot| {
        find_in_semantics(robot, |element| find_text(element, &expected))
    })
    .is_some()
}

fn click_and_wait(robot: &Robot, button_label: &str, expected: &str) -> bool {
    let Some((x, y, w, h)) = find_in_semantics(robot, |element| find_text(element, button_label))
    else {
        return false;
    };
    let _ = robot.click(x + w / 2.0, y + h / 2.0);
    wait_for_label(robot, expected)
}

fn wait_for_atomic(counter: &AtomicU32, expected: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if counter.load(Ordering::Acquire) >= expected {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    counter.load(Ordering::Acquire) >= expected
}

#[composable]
fn PrimaryGpuReader(show_initial: MutableState<bool>, tracker: Rc<RefCell<DeviceTracker>>) {
    if show_initial.get() {
        // First read of `gpu_context()` inside `remember`: unmounting this branch
        // must not release the shared state held by `GpuContextCell`.
        let captured = remember(gpu_context);
        let ready = if captured.with(Option::is_some) {
            "Reader initial"
        } else {
            "Reader empty"
        };
        Text(ready, Modifier::empty().padding(4.0), TextStyle::default());
    } else {
        let count = tracker.borrow_mut().note(gpu_context());
        Text(
            format!("Devices {count}"),
            Modifier::empty().padding(4.0),
            TextStyle::default(),
        );
    }
}

fn drive_primary_robot(robot: Robot) {
    robot_exit::arm_timeout(60);
    if !red_box_shows(&robot) {
        robot_exit::fail(&robot, "the first frame did not show the red box");
    }
    if !click_and_wait(&robot, "Swap reader", "Devices 1") {
        robot_exit::fail(
            &robot,
            "unmounting a remembered gpu_context reader broke the later reader",
        );
    }
    if !click_and_wait(&robot, "Count 0", "Count 1") {
        robot_exit::fail(&robot, "the counter did not count before the loss");
    }
    for (loss, count, devices) in [(1, 2, "Devices 2"), (2, 3, "Devices 3"), (3, 4, "Devices 4")] {
        if let Err(error) = robot.lose_gpu_device(1) {
            robot_exit::fail(&robot, &format!("losing the device failed: {error}"));
        }
        std::thread::sleep(Duration::from_millis(200));
        if !wait_for_label(&robot, devices) {
            robot_exit::fail(
                &robot,
                &format!("gpu_context did not update after loss {loss}"),
            );
        }
        if !red_box_shows(&robot) {
            robot_exit::fail(&robot, &format!("no frame after loss {loss}"));
        }
        if loss == 3 {
            break;
        }
        if !click_and_wait(
            &robot,
            &format!("Count {}", count - 1),
            &format!("Count {count}"),
        ) {
            robot_exit::fail(
                &robot,
                &format!("the counter lost its state or input after loss {loss}"),
            );
        }
    }
    if let Err(error) = robot.lose_gpu_device(1) {
        robot_exit::fail(
            &robot,
            &format!("losing the fourth device in a row failed: {error}"),
        );
    }
}

fn run_primary_window_scenario() {
    let tracker = Rc::new(RefCell::new(DeviceTracker::default()));
    let outcome = robot_launch::launch("GPU Device Loss", 300, 220)
        .with_test_driver(drive_primary_robot)
        .try_run(move || {
            let count = remember(|| mutableStateOf(0u32)).with(|c| *c);
            let show_initial = remember(|| mutableStateOf(true)).with(|s| *s);
            let tracker = Rc::clone(&tracker);
            Column(Modifier::empty(), ColumnSpec::default(), move || {
                Box(
                    Modifier::empty()
                        .size_points(100.0, 60.0)
                        .background(Color::from_rgb_u8(RED[0], RED[1], RED[2])),
                    BoxSpec::default(),
                    || {},
                );
                Text(
                    "Swap reader",
                    Modifier::empty()
                        .padding(4.0)
                        .clickable(move |_| show_initial.set(false)),
                    TextStyle::default(),
                );
                PrimaryGpuReader(show_initial, Rc::clone(&tracker));
                Text(
                    format!("Count {}", count.get()),
                    Modifier::empty()
                        .padding(8.0)
                        .clickable(move |_| count.set(count.get() + 1)),
                    TextStyle::default(),
                );
            });
        });
    if !matches!(outcome, Err(LaunchError::GpuDeviceLost)) {
        eprintln!(
            "FAIL: four device losses in a row should end the app with GpuDeviceLost, got {outcome:?}"
        );
        std::process::exit(1);
    }
}

struct NativeOnlyHandles {
    tracker: DeviceTracker,
    main_window: Option<WindowState>,
    extra_window: Option<WindowState>,
    show_extra: Option<MutableState<bool>>,
}

impl NativeOnlyHandles {
    fn clear_presented(&self) {
        if let Some(window) = self.main_window {
            window.set_presented(false);
        }
        if let Some(window) = self.extra_window {
            window.set_presented(false);
        }
    }

    fn handle_hook(&self, name: &str) -> Result<Option<String>, String> {
        match name {
            HOOK_CLEAR_PRESENTED => {
                self.clear_presented();
                Ok(Some("cleared".to_string()))
            }
            HOOK_CHECK_PRESENTED => {
                let main_ok = self
                    .main_window
                    .is_some_and(WindowState::presented_non_reactive);
                let extra_ok = self
                    .extra_window
                    .is_some_and(WindowState::presented_non_reactive);
                Ok(Some(format!("{}:{}", u8::from(main_ok), u8::from(extra_ok))))
            }
            HOOK_DESTROY_IDLE => {
                let gpu = self
                    .tracker
                    .last
                    .clone()
                    .ok_or("no GPU context recorded yet")?;
                gpu.device.destroy();
                let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
                Ok(Some("destroyed".to_string()))
            }
            HOOK_RESIZE_ONLY => {
                let window = self.main_window.ok_or("missing main window state")?;
                window.set_presented(false);
                let size = window.size_non_reactive();
                window.set_size(Size::new(size.width + 40.0, size.height));
                Ok(Some("resized".to_string()))
            }
            HOOK_OPEN_EXTRA => {
                let show_extra = self.show_extra.ok_or("missing extra window toggle")?;
                self.clear_presented();
                show_extra.set(true);
                Ok(Some("opened".to_string()))
            }
            _ => Err(format!("unknown hook {name:?}")),
        }
    }
}

fn wait_for_presented(robot: &Robot, expected: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let is_expected = || {
        matches!(
            robot.invoke_app_hook(HOOK_CHECK_PRESENTED, ""),
            Ok(Some(status)) if status == expected
        )
    };
    while Instant::now() < deadline {
        if is_expected() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    is_expected()
}

fn drive_native_only_robot(robot: Robot, devices_seen: Arc<AtomicU32>) {
    robot_exit::arm_timeout(60);
    if !wait_for_atomic(&devices_seen, 1, Duration::from_secs(10)) {
        robot_exit::fail(&robot, "native-only window never saw initial GPU context");
    }
    if !wait_for_presented(&robot, "1:0", Duration::from_secs(10)) {
        robot_exit::fail(&robot, "native-only window never presented initial frame");
    }
    let _ = robot.wait_for_idle();
    // Three recoveries in a row are the most. The native window's frames alone
    // show that the fourth device drew, while the primary window stays hidden,
    // so its loss after five seconds starts the count again.
    for loss in 1..=4u32 {
        if loss == 4 {
            std::thread::sleep(Duration::from_millis(5_200));
        }
        if let Err(error) = robot.invoke_app_hook(HOOK_CLEAR_PRESENTED, "") {
            robot_exit::fail(&robot, &format!("clear presented {loss} failed: {error}"));
        }
        if let Err(error) = robot.lose_gpu_device(1) {
            robot_exit::fail(&robot, &format!("native loss {loss} failed: {error}"));
        }
        if !wait_for_atomic(&devices_seen, loss + 1, Duration::from_secs(10)) {
            robot_exit::fail(
                &robot,
                &format!("native loss {loss} did not replace device"),
            );
        }
        if !wait_for_presented(&robot, "1:0", Duration::from_secs(10)) {
            robot_exit::fail(
                &robot,
                &format!("native-only window did not present after loss {loss}"),
            );
        }
        let _ = robot.wait_for_idle();
    }
    // With the async device-lost callback withheld, destroying the idle device
    // must not recover until a draw reports `DeviceInvalid`.
    for (hook, before, expected, expected_presented, what) in [
        (HOOK_RESIZE_ONLY, 5u32, 6u32, "1:0", "resize draw"),
        (HOOK_OPEN_EXTRA, 6u32, 7u32, "1:1", "first-frame draw"),
    ] {
        if let Err(error) = robot.invoke_app_hook(HOOK_DESTROY_IDLE, "") {
            robot_exit::fail(&robot, &format!("{HOOK_DESTROY_IDLE} failed: {error}"));
        }
        std::thread::sleep(Duration::from_millis(400));
        let during_idle = devices_seen.load(Ordering::Acquire);
        if during_idle != before {
            robot_exit::fail(
                &robot,
                &format!(
                    "withheld loss callback unexpectedly recovered before {what} \
                     (expected device count {before}, saw {during_idle})"
                ),
            );
        }
        if let Err(error) = robot.invoke_app_hook(hook, "") {
            robot_exit::fail(&robot, &format!("{hook} failed: {error}"));
        }
        if !wait_for_atomic(&devices_seen, expected, Duration::from_secs(10)) {
            robot_exit::fail(
                &robot,
                &format!("native {what} did not recover after destroy with callback withheld"),
            );
        }
        if !wait_for_presented(&robot, expected_presented, Duration::from_secs(10)) {
            robot_exit::fail(
                &robot,
                &format!("native frames did not come back after {what} recovery"),
            );
        }
        let _ = robot.wait_for_idle();
    }
    let _ = robot.exit();
}

fn run_native_only_scenario() {
    let devices_seen = Arc::new(AtomicU32::new(0));
    let devices_for_driver = Arc::clone(&devices_seen);
    let handles = Rc::new(RefCell::new(NativeOnlyHandles {
        tracker: DeviceTracker::default(),
        main_window: None,
        extra_window: None,
        show_extra: None,
    }));
    let hook_handles = Rc::clone(&handles);
    let outcome = robot_launch::launch("GPU Native Loss", 240, 140)
        .with_headless(false)
        .with_robot_app_hook(move |name, _| hook_handles.borrow().handle_hook(&name))
        .with_test_driver(move |robot| drive_native_only_robot(robot, devices_for_driver))
        .try_run(move || {
            let main_window = rememberWindowState(200.0, 120.0);
            let extra_window = rememberWindowState(160.0, 100.0);
            let show_extra = remember(|| mutableStateOf(false)).with(|s| *s);
            let seen = {
                let mut state = handles.borrow_mut();
                state.main_window = Some(main_window);
                state.extra_window = Some(extra_window);
                state.show_extra = Some(show_extra);
                state.tracker.note(gpu_context())
            };
            devices_seen.store(seen, Ordering::Release);
            Box(
                Modifier::empty()
                    .window(WindowConfig::new("GPU Native Only", 200.0, 120.0).with_state(main_window))
                    .fill_max_size()
                    .background(Color::from_rgb_u8(RED[0], RED[1], RED[2])),
                BoxSpec::default(),
                move || {
                    Text(
                        format!("Native devices {seen}"),
                        Modifier::empty().padding(8.0),
                        TextStyle::default(),
                    );
                },
            );
            if show_extra.get() {
                Box(
                    Modifier::empty()
                        .window(
                            WindowConfig::new("GPU Native Extra", 160.0, 100.0)
                                .with_state(extra_window),
                        )
                        .fill_max_size()
                        .background(Color::from_rgb_u8(40, 140, 220)),
                    BoxSpec::default(),
                    || {},
                );
            }
        });
    if let Err(error) = outcome {
        eprintln!("FAIL: native-window-only recovery exited with error: {error:?}");
        std::process::exit(1);
    }
}

fn drive_initial_loss_robot(robot: Robot) {
    robot_exit::arm_timeout(60);
    if !wait_for_label(&robot, "Devices 2") {
        robot_exit::fail(
            &robot,
            "initial device loss before first surface configure did not replace device",
        );
    }
    if let Err(error) = robot.wait_for_present_frame() {
        robot_exit::fail(
            &robot,
            &format!("primary window did not present recovered initial frame: {error}"),
        );
    }
    if !click_and_wait(&robot, "Count 0", "Count 1") {
        robot_exit::fail(
            &robot,
            "counter did not respond after initial device loss recovery",
        );
    }
    if let Err(error) = robot.wait_for_present_frame() {
        robot_exit::fail(
            &robot,
            &format!("primary window did not present after post-recovery click: {error}"),
        );
    }
    if !red_box_shows(&robot) {
        robot_exit::fail(
            &robot,
            "primary window did not present after initial device loss recovery",
        );
    }
    drop(robot.exit());
}

fn run_initial_loss_scenario() {
    let tracker = Rc::new(RefCell::new(DeviceTracker::default()));
    let outcome = robot_launch::launch("GPU Initial Loss", 300, 220)
        .with_headless(false)
        .with_test_driver(drive_initial_loss_robot)
        .try_run(move || {
            let count = remember(|| mutableStateOf(0u32)).with(|c| *c);
            let devices = tracker.borrow_mut().note(gpu_context());
            Column(Modifier::empty(), ColumnSpec::default(), move || {
                Box(
                    Modifier::empty()
                        .size_points(100.0, 60.0)
                        .background(Color::from_rgb_u8(RED[0], RED[1], RED[2])),
                    BoxSpec::default(),
                    || {},
                );
                Text(
                    format!("Devices {devices}"),
                    Modifier::empty().padding(4.0),
                    TextStyle::default(),
                );
                Text(
                    format!("Count {}", count.get()),
                    Modifier::empty()
                        .padding(8.0)
                        .clickable(move |_| count.set(count.get() + 1)),
                    TextStyle::default(),
                );
            });
        });
    if let Err(error) = outcome {
        eprintln!("FAIL: initial device loss recovery exited with error: {error:?}");
        std::process::exit(1);
    }
}

fn run_subprocess(env_key: &str, extra_args: &[&str], label: &str) {
    let status = Command::new(std::env::current_exe().expect("robot executable"))
        .arg("robot_gpu_device_loss")
        .arg(WITHHOLD_CALLBACK_ARG)
        .args(extra_args)
        .env(env_key, "1")
        .status()
        .unwrap_or_else(|error| panic!("spawn {label} GPU device loss check: {error}"));
    if !status.success() {
        eprintln!("FAIL: {label} GPU device loss subprocess exited with {status}");
        std::process::exit(1);
    }
}

pub(crate) fn main() {
    env_logger::init();
    if std::env::var_os(NATIVE_ONLY_ENV).is_some() {
        run_native_only_scenario();
        return;
    }
    if std::env::var_os(INITIAL_LOSS_ENV).is_some() {
        run_initial_loss_scenario();
        return;
    }
    run_primary_window_scenario();
    run_subprocess(INITIAL_LOSS_ENV, &[LOSE_INITIAL_ARG], "initial");
    run_subprocess(NATIVE_ONLY_ENV, &[], "native-only");
    println!(
        "PASS: GPU device loss covered remembered first-read unmount, replacement updates, initial pre-configure loss recovery, native-only recovery across four losses, resize/first-frame DeviceInvalid, and four consecutive losses"
    );
}
