use std::{cell::RefCell, rc::Rc};

use super::*;

#[test]
fn test_robot_creation() {
    let robot = create_headless_robot_test(800, 600, || {});

    assert_eq!(robot.viewport_size(), (800, 600));
}

#[test]
fn test_robot_click() {
    let mut robot = create_headless_robot_test(800, 600, || {});

    robot.click_at(100.0, 100.0);
}

#[test]
fn test_robot_drag() {
    let mut robot = create_headless_robot_test(800, 600, || {});

    robot.drag(0.0, 0.0, 100.0, 100.0);
}

#[test]
fn robot_advance_time_uses_supplied_frame_delta() {
    let mut robot = create_headless_robot_test(800, 600, || {});

    robot.advance_time(16_000_000);
    assert_eq!(robot.frame_time_nanos(), 16_000_000);

    robot.advance_time(8_000_000);
    assert_eq!(robot.frame_time_nanos(), 24_000_000);
}

#[test]
fn robot_idle_pump_settles_a_healthy_app_far_inside_its_budget() {
    let mut robot = create_headless_robot_test(800, 600, || {});

    for _ in 0..HEADLESS_IDLE_UPDATE_LIMIT {
        robot.wait_for_idle();
        assert!(!robot.shell_mut().needs_redraw());
    }
}

#[derive(Default)]
struct NeverWarmRenderer {
    inner: TestRenderer,
}

#[test]
fn robot_idle_pump_advances_the_animation_clock_until_a_draw_settles() {
    let finished = Rc::new(std::cell::Cell::new(false));
    let drawn = Rc::clone(&finished);
    let mut robot = create_headless_robot_test(100, 100, move || {
        let clock = cranpose_core::with_current_composer(cranpose_core::Composer::runtime_handle);
        let drawn = Rc::clone(&drawn);
        cranpose_ui::Box(
            cranpose_ui::Modifier::empty()
                .size_points(20.0, 20.0)
                .draw_behind(move |_| {
                    let done = clock
                        .last_frame_time_nanos()
                        .is_some_and(|time| time >= 100_000_000);
                    drawn.set(done);
                    if !done {
                        cranpose_ui::request_current_draw_redraw();
                    }
                }),
            cranpose_ui::BoxSpec::default(),
            || {},
        );
    });

    robot.wait_for_idle();
    assert!(finished.get());
    assert!(robot.frame_time_nanos() >= 100_000_000);
    assert!(!robot.shell_mut().needs_redraw());
}

impl Renderer for NeverWarmRenderer {
    type Scene = Scene;
    type Error = ();

    fn attach_app_context_services(&mut self, app_context: &cranpose_ui::AppContext) {
        self.inner.attach_app_context_services(app_context);
    }

    fn scene(&self) -> &Self::Scene {
        self.inner.scene()
    }

    fn scene_mut(&mut self) -> &mut Self::Scene {
        self.inner.scene_mut()
    }

    fn rebuild_scene_from_applier(
        &mut self,
        applier: &mut MemoryApplier,
        root: NodeId,
        viewport: Size,
    ) -> Result<(), Self::Error> {
        self.inner
            .rebuild_scene_from_applier(applier, root, viewport)
    }

    fn needs_frame_warmup(&self) -> bool {
        true
    }
}

#[test]
#[should_panic(expected = "still wants a redraw after")]
fn robot_idle_pump_fails_loudly_when_the_shell_never_settles() {
    let mut robot = RobotTestRule::new(800, 600, NeverWarmRenderer::default(), || {});

    robot.wait_for_idle();
}

// An update by the time of the machine puts the frames ahead of the robot's.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the time of the machine has to pass, as on a slow one"
)]
fn a_robot_goes_on_from_a_frame_at_the_time_of_the_machine() {
    let frames = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&frames);
    let mut robot = create_headless_robot_test(100, 100, move || {
        let seen = Rc::clone(&seen);
        cranpose_core::LaunchedEffect((), async move |scope| {
            let clock = scope.runtime().frame_clock();
            while scope.is_active() {
                let time = clock.next_frame().await;
                seen.borrow_mut().push(time);
            }
        });
    });
    std::thread::sleep(std::time::Duration::from_millis(100));
    robot.shell_mut().update();
    robot.advance_time(FRAME_NANOS);
    robot.advance_time(FRAME_NANOS);
    let frames = frames.borrow();
    let steps: Vec<u64> = frames.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(steps.last(), Some(&FRAME_NANOS), "frames {frames:?}");
    assert!(frames.last() >= Some(&100_000_000), "frames {frames:?}");
}
