#![cfg(all(windows, not(feature = "host-timers")))]

use std::time::{Duration, Instant};

use cranpose_core::delay;

use crate::finish::finish;

#[test]
fn a_delay_shorter_than_a_tick_does_not_wait_for_the_tick() {
    // The clock ticks every 15.6 ms. A wait for it is short now and then, when
    // it starts just before a tick, so the median of the waits counts.
    for time in [1, 2, 4].map(Duration::from_millis) {
        let mut waits: Vec<Duration> = (0..21)
            .map(|_| {
                let start = Instant::now();
                finish(delay(time));
                start.elapsed()
            })
            .collect();
        waits.sort_unstable();
        let median = waits[waits.len() / 2];
        assert!(
            (time..Duration::from_millis(8)).contains(&median),
            "a delay of {time:?} took {median:?}: {waits:?}"
        );
    }
}
