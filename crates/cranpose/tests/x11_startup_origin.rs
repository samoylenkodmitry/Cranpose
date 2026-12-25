// On X11, the primary window's screen origin is synced lazily on the first
// pointer event instead of eagerly at Frame 0: in-window popups position
// accurately before any pointer event, and the very first click delivers a
// valid `PointerEvent::screen_position` with zero prior `Moved`/`PointerMoved`.

#![forbid(unsafe_code)]

const TEST_NAME: &str = "x11_popup_and_first_pointer_event_work_with_lazy_screen_origin";

#[path = "support/display_test.rs"]
mod display_test;

fn main() {
    display_test::run(TEST_NAME, || {
        #[cfg(target_os = "linux")]
        linux::runs_popup_and_first_click();
    });
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        rc::Rc,
        sync::{Arc, Mutex, mpsc},
    };

    use cranpose::{AppLauncher, Box, BoxSpec, Color, Modifier, Robot, Text, TextStyle};
    use cranpose_foundation::PointerEventKind;
    use cranpose_ui::{Point, PointerInputScope, widgets::PopupAnchored};

    type RecordedScreenPos = Arc<Mutex<Option<Option<Point>>>>;

    fn verify_screen_position(
        observed: Option<Option<Point>>,
        click_x: f32,
        click_y: f32,
    ) -> Result<(), String> {
        match observed {
            Some(Some(pos)) if pos.x.is_finite() && pos.y.is_finite() => {
                if pos.x < click_x - 1.0 || pos.y < click_y - 1.0 {
                    return Err(format!(
                        "screen_position {pos:?} smaller than local click ({click_x}, {click_y})"
                    ));
                }
                Ok(())
            }
            other => Err(format!(
                "expected valid Some(screen_position) on first click, got {other:?}"
            )),
        }
    }

    fn drive_popup_and_click(robot: &Robot, recorded: &RecordedScreenPos) -> Result<(), String> {
        robot.pump_frames(2)?;
        let popup_bounds = robot
            .find_text_bounds("Popup Ready")?
            .ok_or_else(|| "popup text not found before pointer event".to_string())?;
        // Anchor sits at (16, 16) with offset (0, 32) -> popup starts near (16, 48).
        if popup_bounds.0 < 10.0 || popup_bounds.1 < 40.0 {
            return Err(format!(
                "popup positioned unexpectedly before pointer event: {popup_bounds:?}"
            ));
        }
        // First primary pointer event with zero prior Moved / PointerMoved.
        let click_x = popup_bounds.0 + popup_bounds.2 * 0.5;
        let click_y = popup_bounds.1 + popup_bounds.3 * 0.5;
        robot.click(click_x, click_y)?;
        robot.pump_frames(1)?;
        let observed = *recorded.lock().map_err(|_| "mutex poisoned".to_string())?;
        verify_screen_position(observed, click_x, click_y)
    }

    fn popup_content(recorded: RecordedScreenPos) {
        let handler_recorded = Rc::new(recorded);
        Box(
            Modifier::empty().size_points(140.0, 44.0).pointer_input(
                (),
                move |scope: PointerInputScope| {
                    let handler_recorded = Rc::clone(&handler_recorded);
                    async move {
                        scope
                            .await_pointer_event_scope(|await_scope| async move {
                                loop {
                                    let event = await_scope.await_pointer_event().await;
                                    if event.kind == PointerEventKind::Down
                                        && let Ok(mut slot) = handler_recorded.lock()
                                        && slot.is_none()
                                    {
                                        *slot = Some(event.screen_position);
                                    }
                                }
                            })
                            .await;
                    }
                },
            ),
            BoxSpec::default(),
            || {
                Text("Popup Ready", Modifier::empty(), TextStyle::default());
            },
        );
    }

    pub(super) fn runs_popup_and_first_click() {
        let first_screen_pos: RecordedScreenPos = Arc::new(Mutex::new(None));
        let recorded = Arc::clone(&first_screen_pos);
        let check_recorded = Arc::clone(&first_screen_pos);
        let (sender, receiver) = mpsc::sync_channel(1);

        AppLauncher::new()
            .with_title("Lazy screen origin")
            .with_size(320, 240)
            .with_developer_inspector(false)
            .with_test_driver(move |robot| {
                let result = drive_popup_and_click(&robot, &check_recorded);
                let exited = robot.exit();
                sender
                    .send(result.and(exited))
                    .expect("launch waits for driver result");
            })
            .try_run(move || {
                let recorded = Arc::clone(&recorded);
                Box(
                    Modifier::empty()
                        .fill_max_size()
                        .background(Color(0.15, 0.2, 0.25, 1.0))
                        .padding(16.0),
                    BoxSpec::default(),
                    move || {
                        let recorded = Arc::clone(&recorded);
                        PopupAnchored(
                            Modifier::empty().size_points(60.0, 24.0),
                            true,
                            Point { x: 0.0, y: 32.0 },
                            || {},
                            move || popup_content(Arc::clone(&recorded)),
                        );
                    },
                );
            })
            .expect("launch succeeds on X11 display");

        receiver
            .recv()
            .expect("driver reports")
            .expect("popup and lazy screen origin test passes");
    }
}
