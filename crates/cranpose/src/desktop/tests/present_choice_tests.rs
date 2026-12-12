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
    Some(choice.note((ms(work_ms), Instant::now() + SETTLED), INTERVAL, heading))
}

#[test]
fn the_window_takes_the_thread_only_past_the_take_share() {
    let Some(at_share) = decide(11.0, PresentMode::Inline) else {
        return;
    };
    assert_eq!(at_share, None, "work at 1.1 intervals stays inline");
    assert_eq!(
        decide(11.2, PresentMode::Inline),
        Some(Some(PresentMode::Thread))
    );
    assert_eq!(decide(9.5, PresentMode::Inline), Some(None));
}

// Frames on the thread, or on their way to a thread being prepared, go back
// to the loop: a move whose work fell is dropped.
#[test]
fn the_window_leaves_the_thread_only_under_the_leave_share() {
    let Some(at_share) = decide(8.0, PresentMode::Thread) else {
        return;
    };
    assert_eq!(at_share, None, "work at 0.8 intervals stays on the thread");
    assert_eq!(
        decide(7.8, PresentMode::Thread),
        Some(Some(PresentMode::Inline))
    );
    assert_eq!(decide(9.5, PresentMode::Thread), Some(None));
}

#[test]
fn no_change_comes_before_the_dwell_after_launch_or_a_restart() {
    let Some(mut choice) = measured() else {
        return;
    };
    let start = Instant::now();
    let heavy = ms(30.0);
    assert_eq!(
        choice.note((heavy, start + ms(1_500.0)), INTERVAL, PresentMode::Inline),
        None,
        "a launch decides nothing for two seconds"
    );
    assert_eq!(
        choice.note((heavy, start + ms(2_500.0)), INTERVAL, PresentMode::Inline),
        Some(PresentMode::Thread)
    );
    choice.restart(start + SETTLED);
    assert_eq!(
        choice.note(
            (heavy, start + SETTLED + ms(1_900.0)),
            INTERVAL,
            PresentMode::Inline
        ),
        None,
        "a restart decides nothing for two seconds"
    );
    assert_eq!(
        choice.note(
            (heavy, start + SETTLED + ms(2_100.0)),
            INTERVAL,
            PresentMode::Inline
        ),
        Some(PresentMode::Thread)
    );
}

#[test]
fn a_headless_window_never_moves() {
    let mut choice = PresentChoice::new(FrameDriver::Headless);
    let now = Instant::now() + SETTLED;
    assert_eq!(choice.start(), PresentMode::Inline);
    assert_eq!(
        choice.note((ms(50.0), now), INTERVAL, PresentMode::Inline),
        None
    );
}
