//! Into how many submits the draws of an app's shaders go.

use std::time::Duration;

use cranpose_shader_passes::{DrawCosts, EstimatedDrawCosts, TimedBand, TimedDraw};

const SIZE: (u32, u32) = (2000, 1000);
const HEAVY: u64 = 60_000;

fn costs() -> EstimatedDrawCosts {
    let costs = EstimatedDrawCosts::default();
    costs.note_shader(1, HEAVY);
    costs.note_shader(2, 300);
    costs
}

// Draws the heavy shader, whose submits polls found done: `polls` gives the
// time of each in milliseconds after the first submit and how many it found.
fn draw(costs: &EstimatedDrawCosts, polls: &[(u64, u32)]) -> Option<Vec<u8>> {
    let done: Vec<_> = polls
        .iter()
        .flat_map(|&(at, found)| (0..found).map(move |_| Duration::from_millis(at)))
        .collect();
    assert_eq!(done.len(), costs.submits(1, SIZE) as usize, "a time each");
    costs.learn(TimedDraw {
        source: 1,
        size: SIZE,
        done: &done,
    })
}

// A poll for each of the 28 submits of a first draw, `ms` apart.
fn every(ms: u64) -> Vec<(u64, u32)> {
    (1..=28).map(|at| (ms * at, 1)).collect()
}

#[test]
fn only_a_heavy_draw_splits_before_any_was_timed() {
    let costs = costs();
    assert_eq!(costs.submits(1, SIZE), 28, "120 billion operations by 2^32");
    assert_eq!(costs.submits(2, SIZE), 1, "600 million operations");
    assert_eq!(costs.submits(1, (200, 200)), 1, "few pixels");
    assert_eq!(costs.submits(1, (2_000_000, 3)), 3, "a pixel row is whole");
    assert_eq!(costs.submits(1, (0, 0)), 1, "no pixels");
    assert_eq!(costs.submits(9, SIZE), 1, "a shader that nobody noted");
}

#[test]
fn a_timed_draw_sizes_the_submits_of_the_next_one() {
    let costs = costs();
    draw(&costs, &every(25));
    assert_eq!(costs.submits(1, SIZE), 7, "700 ms in submits of 100 ms");
    costs.note_shader(3, HEAVY);
    assert_eq!(costs.submits(3, SIZE), 7, "the device's pace");
}

#[test]
fn a_slow_device_gets_smaller_submits() {
    let costs = costs();
    draw(&costs, &every(400));
    assert_eq!(costs.submits(1, SIZE), 112, "11.2 s in submits of 100 ms");
}

#[test]
fn a_draw_that_proves_fast_stays_whole_and_a_late_poll_proves_nothing() {
    let costs = costs();
    assert_eq!(draw(&costs, &[(30_000, 28)]), None, "one poll");
    // The queue's own polls found ten parts within the submits. The next
    // frame came late.
    assert_eq!(draw(&costs, &[(1, 10), (30_000, 18)]), None, "two polls");
    assert_eq!(costs.submits(1, SIZE), 28, "it may have ended long before");
    draw(&costs, &[(16, 28)]);
    assert_eq!(costs.submits(1, SIZE), 1, "the whole draw took 16 ms");
}

#[test]
fn the_next_launch_starts_with_the_paces_of_this_one() {
    let first = costs();
    let told = draw(&first, &every(25)).expect("a first pace");
    let next = costs();
    assert_eq!(next.resume(&told), told, "all that is known");
    assert_eq!(next.submits(1, SIZE), 7, "the first draw's submits");
    let faster = draw(&next, &[(16, 7)]).expect("another pace");
    assert_eq!(faster.len(), told.len(), "one pace a shader");
    // The records of earlier launches may come after the first draws.
    assert_eq!(next.resume(&told), faster, "the newest pace holds");
    assert_eq!(next.submits(1, SIZE), 1, "a shader that proved fast");
}

#[test]
fn one_band_of_a_draw_tells_the_pace_of_the_whole() {
    // The submits of a whole draw after a band of a twentieth of it, which the
    // GPU was seen at work on and then found done with.
    let after = |at_work, done| {
        let costs = costs();
        let told = costs.learn_band(TimedBand {
            source: 1,
            pixels: 100_000,
            at_work: Duration::from_millis(at_work),
            done: Duration::from_millis(done),
        });
        (told.is_some(), costs.submits(1, SIZE))
    };
    assert_eq!(after(0, 16), (true, 4), "320 ms at most");
    assert_eq!(after(400, 416), (true, 80), "8 s at least");
    assert_eq!(after(0, 30_000), (false, 28), "a late look proves nothing");
}
