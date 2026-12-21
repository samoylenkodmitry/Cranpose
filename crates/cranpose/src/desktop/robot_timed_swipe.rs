use cranpose_app_shell::{AppShell, PointerSource};
use cranpose_render_wgpu::WgpuRenderer;

use super::super::RobotController;
use crate::robot::TimedSwipe;

// Runs `swipe` as one touch gesture whose samples carry event times on the
// controller's clock, `step_ms` apart, and returns whether it dirtied the
// picture. The release shares the last move's time, so the gesture ends in
// motion however long the app takes for each sample.
pub(super) fn run(
    app: &mut AppShell<WgpuRenderer>,
    controller: &mut RobotController,
    swipe: TimedSwipe,
) -> bool {
    let start_ms =
        i64::try_from(controller.timed_input_epoch.elapsed().as_millis()).unwrap_or(i64::MAX);
    let event_time = |app: &AppShell<WgpuRenderer>, step: u16| {
        let at_ms = start_ms + i64::from(step) * i64::from(swipe.step_ms);
        app.realtime_pointer_event_time(Some(at_ms))
    };
    let point = |step: u16| {
        let t = f32::from(step) / f32::from(swipe.steps);
        (
            swipe.from.0 + (swipe.to.0 - swipe.from.0) * t,
            swipe.from.1 + (swipe.to.1 - swipe.from.1) * t,
        )
    };
    app.set_pointer_source(PointerSource::Touch);
    let down = event_time(app, 0);
    let mut dirty = app.set_cursor_at_event_time(swipe.from.0, swipe.from.1, down);
    controller.begin_synthetic_primary_gesture();
    dirty |= app.pointer_pressed_at_event_time(down);
    for step in 1..=swipe.steps {
        let (x, y) = point(step);
        let time = event_time(app, step);
        dirty |= app.set_cursor_at_event_time(x, y, time);
    }
    dirty |= app.pointer_released_at_event_time(event_time(app, swipe.steps));
    controller.end_synthetic_primary_gesture();
    dirty
}
