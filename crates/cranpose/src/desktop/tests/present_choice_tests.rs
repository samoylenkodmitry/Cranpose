use std::time::{Duration, Instant};

use super::{FrameDriver, PresentChoice, PresentMode};

const INTERVAL: Duration = Duration::from_millis(10);
const SETTLED: Duration = Duration::from_secs(3);

fn ms(value: f64) -> Duration {
    Duration::from_secs_f64(value / 1000.0)
}

// A measured choice, unless the environment pins one.
fn measured() -> Option<PresentChoice> {
    let choice = PresentChoice::new(FrameDriver::User);
    choice.pinned().is_none().then_some(choice)
}

// What a settled window heading for `heading` makes of frames that each
// take `work_ms`.
fn decide(work_ms: f64, heading: PresentMode) -> Option<Option<PresentMode>> {
    let mut choice = measured()?;
    let start = Instant::now();
    choice.restart(start);
    Some(choice.note((ms(work_ms), start + SETTLED), INTERVAL, heading))
}

#[test]
fn the_window_takes_the_thread_only_past_the_take_share() {
    let Some(at_share) = decide(9.5, PresentMode::Inline) else {
        return;
    };
    assert_eq!(at_share, None, "work at 0.95 intervals stays inline");
    assert_eq!(
        decide(9.7, PresentMode::Inline),
        Some(Some(PresentMode::Thread)),
        "work past 0.95 intervals takes the thread"
    );
    assert_eq!(
        decide(8.5, PresentMode::Inline),
        Some(None),
        "work inside the deadband stays inline"
    );
}

// Frames on the thread, or on their way to a thread being prepared, go back
// to the loop: a move whose work fell is dropped.
#[test]
fn the_window_leaves_the_thread_only_under_the_leave_share() {
    let Some(at_share) = decide(7.5, PresentMode::Thread) else {
        return;
    };
    assert_eq!(at_share, None, "work at 0.75 intervals stays on the thread");
    assert_eq!(
        decide(7.3, PresentMode::Thread),
        Some(Some(PresentMode::Inline)),
        "work under 0.75 intervals leaves the thread"
    );
    assert_eq!(
        decide(8.5, PresentMode::Thread),
        Some(None),
        "work inside the deadband stays on the thread"
    );
}

#[test]
fn heavy_launch_takes_the_thread_after_the_heavy_streak_and_keeps_switch_dwell() {
    let Some(mut choice) = measured() else {
        return;
    };
    let start = Instant::now();
    let heavy = ms(15.0);
    assert_eq!(
        choice.note((heavy, start), INTERVAL, PresentMode::Inline),
        None,
        "frame 0 sets the launch clock and does not switch"
    );
    for frame in 1..=3 {
        assert_eq!(
            choice.note(
                (heavy, start + ms(frame as f64 * 20.0)),
                INTERVAL,
                PresentMode::Inline,
            ),
            None,
            "fewer than four consecutive back-to-back over-budget frames do not switch (frame {frame})"
        );
    }
    assert_eq!(
        choice.note((heavy, start + ms(80.0)), INTERVAL, PresentMode::Inline),
        Some(PresentMode::Thread),
        "four consecutive back-to-back over-budget frames at launch take the thread promptly"
    );
    choice.restart(start + SETTLED);
    assert_eq!(
        choice.note(
            (heavy, start + SETTLED + ms(1_900.0)),
            INTERVAL,
            PresentMode::Inline,
        ),
        None,
        "a restart decides nothing for two seconds"
    );
    assert_eq!(
        choice.note(
            (heavy, start + SETTLED + ms(2_100.0)),
            INTERVAL,
            PresentMode::Inline,
        ),
        Some(PresentMode::Thread),
        "a restart allows a move once the two-second dwell elapses"
    );
}

#[test]
fn three_heavy_startup_frames_followed_by_light_frames_stay_inline() {
    let Some(mut choice) = measured() else {
        return;
    };
    let start = Instant::now();
    let display = ms(5.0);
    assert_eq!(
        choice.note((ms(400.0), start), display, PresentMode::Inline),
        None,
        "frame 0 sets the launch clock"
    );
    for frame in 1..=3 {
        assert_eq!(
            choice.note(
                (ms(12.0), start + ms(frame as f64 * 12.0)),
                display,
                PresentMode::Inline,
            ),
            None,
            "a short three-frame startup burst does not switch (frame {frame})"
        );
    }
    for frame in 4..=50 {
        let now = start + ms(36.0 + (frame - 3) as f64 * 5.0);
        assert_eq!(
            choice.note((ms(2.0), now), display, PresentMode::Inline),
            None,
            "light steady frames after a three-frame startup burst stay inline (frame {frame})"
        );
    }
}

#[test]
fn light_frame_then_four_back_to_back_heavy_frames_take_the_thread() {
    let Some(mut choice) = measured() else {
        return;
    };
    let start = Instant::now();
    let display = ms(5.0);
    assert_eq!(
        choice.note((ms(20.0), start), display, PresentMode::Inline),
        None,
        "frame 0 sets the launch clock"
    );
    assert_eq!(
        choice.note((ms(1.0), start + ms(5.0)), display, PresentMode::Inline),
        None,
        "light frame 1 stays inline"
    );
    for frame in 1..=3 {
        assert_eq!(
            choice.note(
                (ms(5.2), start + ms(5.0 + frame as f64 * 6.0)),
                display,
                PresentMode::Inline,
            ),
            None,
            "fewer than four consecutive heavy frames stay inline (frame {frame})"
        );
    }
    assert_eq!(
        choice.note((ms(5.2), start + ms(29.0)), display, PresentMode::Inline,),
        Some(PresentMode::Thread),
        "four consecutive back-to-back over-budget frames take the thread even after an early light frame"
    );
}

#[test]
fn slow_startup_frames_followed_by_light_frames_stay_inline() {
    let Some(mut choice) = measured() else {
        return;
    };
    let start = Instant::now();
    let display = ms(5.0);
    assert_eq!(
        choice.note((ms(400.0), start), display, PresentMode::Inline),
        None,
        "frame 0 launch spike does not switch"
    );
    assert_eq!(
        choice.note((ms(25.0), start + ms(25.0)), display, PresentMode::Inline),
        None,
        "frame 1 upload spike does not switch"
    );
    for frame in 2..=50 {
        let now = start + ms(25.0 + (frame - 1) as f64 * 5.0);
        assert_eq!(
            choice.note((ms(2.5), now), display, PresentMode::Inline),
            None,
            "light steady frames after a heavy launch stay inline (frame {frame})"
        );
    }
}

#[test]
fn sparse_heavy_frames_at_launch_wait_for_the_frame_floor() {
    let Some(mut choice) = measured() else {
        return;
    };
    let start = Instant::now();
    assert_eq!(
        choice.note((ms(30.0), start), INTERVAL, PresentMode::Inline),
        None,
        "frame 0 sets the launch clock"
    );
    for frame in 1..=7 {
        assert_eq!(
            choice.note(
                (ms(30.0), start + ms(frame as f64 * 100.0)),
                INTERVAL,
                PresentMode::Inline,
            ),
            None,
            "fewer than 8 steady frames never switch even past the launch dwell (frame {frame})"
        );
    }
    assert_eq!(
        choice.note((ms(30.0), start + ms(800.0)), INTERVAL, PresentMode::Inline),
        Some(PresentMode::Thread),
        "the eighth steady heavy frame past the launch dwell takes the thread"
    );
}

#[test]
fn a_headless_window_never_moves() {
    let mut choice = PresentChoice::new(FrameDriver::Headless);
    let now = Instant::now() + SETTLED;
    assert_eq!(
        choice.start(),
        PresentMode::Inline,
        "headless starts inline"
    );
    assert_eq!(
        choice.note((ms(50.0), now), INTERVAL, PresentMode::Inline),
        None,
        "headless never moves"
    );
}
