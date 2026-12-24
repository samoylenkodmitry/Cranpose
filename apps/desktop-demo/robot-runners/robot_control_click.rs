// On macOS a click with Control held is a click of the secondary button, and
// it stays one when the key goes up before the button. The events are the
// system's own, sent to the window by AppKit.

#[cfg(not(target_os = "macos"))]
pub(crate) fn main() {
    println!("skipped: Control makes another click on macOS alone");
}

#[cfg(target_os = "macos")]
pub(crate) use on_macos::main;

#[cfg(target_os = "macos")]
mod on_macos {
    use std::{cell::RefCell, rc::Rc, thread, time::Duration};

    use cranpose::Robot;
    use cranpose_ui::{
        Box, BoxSpec, Modifier, PointerButton, PointerEventKind, PointerInputScope,
    };
    use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_foundation::NSPoint;

    use crate::{robot_exit, robot_launch};

    const TITLE: &str = "Control Click";
    const NO_KEY: NSEventModifierFlags = NSEventModifierFlags::empty();
    const CONTROL: NSEventModifierFlags = NSEventModifierFlags::Control;

    type Seen = Rc<RefCell<Vec<PointerEventKind>>>;

    fn post(kind: NSEventType, keys: NSEventModifierFlags) {
        dispatch2::run_on_main(move |main_thread| {
            let app = NSApplication::sharedApplication(main_thread);
            let window = app
                .windows()
                .iter()
                .find(|window| window.title().to_string() == TITLE)
                .expect("the window is open");
            let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                NSPoint::new(100.0, 50.0),
                keys,
                0.0,
                window.windowNumber(),
                None,
                0,
                1,
                1.0,
            )
            .expect("AppKit makes the event");
            app.postEvent_atStart(&event, false);
        });
    }

    fn click(robot: &Robot, keys: &str, expected: [PointerEventKind; 2]) {
        robot
            .invoke_app_hook("click", keys)
            .expect("the events are posted");
        thread::sleep(Duration::from_millis(500));
        let seen = robot.invoke_app_hook("seen", "");
        println!("{keys}: {seen:?}");
        if seen != Ok(Some(format!("{expected:?}"))) {
            robot_exit::fail(robot, &format!("{keys}: expected {expected:?}"));
        }
    }

    fn drive(robot: Robot) {
        robot_exit::arm_timeout(60);
        robot
            .wait_for_idle()
            .expect("the window presents its first frame");
        let primary = [PointerEventKind::Down, PointerEventKind::Up];
        let secondary = [
            PointerEventKind::ButtonDown(PointerButton::Secondary),
            PointerEventKind::ButtonUp(PointerButton::Secondary),
        ];
        click(&robot, "no key", primary);
        click(&robot, "Control", secondary);
        click(&robot, "Control at the press", secondary);
        click(&robot, "Control at the release", primary);
        println!("PASS: a click with Control held is one of the secondary button");
        let _ = robot.exit();
    }

    pub(crate) fn main() {
        env_logger::init();
        let seen = Seen::default();
        let told = Rc::clone(&seen);
        robot_launch::launch(TITLE, 200, 100)
            .with_headless(false)
            .with_robot_app_hook(move |name, keys| {
                if name == "seen" {
                    return Ok(Some(format!("{:?}", told.take())));
                }
                let (at_press, at_release) = match keys.as_str() {
                    "Control" => (CONTROL, CONTROL),
                    "Control at the press" => (CONTROL, NO_KEY),
                    "Control at the release" => (NO_KEY, CONTROL),
                    _ => (NO_KEY, NO_KEY),
                };
                post(NSEventType::LeftMouseDown, at_press);
                post(NSEventType::LeftMouseUp, at_release);
                Ok(None)
            })
            .with_test_driver(drive)
            .run(move || {
                let seen = Rc::clone(&seen);
                Box(
                    Modifier::empty().fill_max_size().pointer_input(
                        (),
                        move |scope: PointerInputScope| listen(scope, Rc::clone(&seen)),
                    ),
                    BoxSpec::default(),
                    || {},
                );
            });
    }

    async fn listen(scope: PointerInputScope, seen: Seen) {
        scope
            .await_pointer_event_scope(|scope| async move {
                loop {
                    let kind = scope.await_pointer_event().await.kind;
                    if matches!(
                        kind,
                        PointerEventKind::Down
                            | PointerEventKind::Up
                            | PointerEventKind::ButtonDown(_)
                            | PointerEventKind::ButtonUp(_)
                    ) {
                        seen.borrow_mut().push(kind);
                    }
                }
            })
            .await;
    }
}
