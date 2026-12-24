use web_time::{Duration, Instant};

use super::{DrawCosts, DrawSplit, PipelineRecorder};
use crate::pipeline_records::{decode_visited, merge_visited};

const AREA: (u32, u32, u32, u32) = (40, 100, 2000, 1000);
const HEAVY: u64 = 60_000;

fn costs() -> DrawCosts {
    let costs = DrawCosts::new(PipelineRecorder::default());
    costs.note_shader(1, HEAVY);
    costs.note_shader(2, 300);
    costs
}

fn parts(costs: &DrawCosts) -> u32 {
    costs.split(1, AREA).map_or(1, |split| split.parts)
}

// Tells `split` that polls found its parts done: `polls` gives the time of
// each in milliseconds after the submit and how many parts it found.
fn draw(split: &DrawSplit, polls: &[(u64, u32)]) {
    let start = Instant::now();
    split.clock.times().submitted = Some(start);
    for &(at, found) in polls {
        for _ in 0..found {
            split.clock.part_done(start + Duration::from_millis(at));
        }
    }
}

#[test]
fn a_draw_splits_into_rows_that_cover_its_area_once() {
    let split = costs()
        .split(1, AREA)
        .expect("120 billion operations split");
    let mut next = AREA.1;
    for (x, y, width, height) in split.rows() {
        assert_eq!((x, y, width), (AREA.0, next, AREA.2), "a row of the area");
        assert!(height > 0, "an empty row at {y}");
        next += height;
    }
    assert_eq!(next, AREA.1 + AREA.3, "the rows end with the area");
    let light = costs().split(2, AREA);
    assert!(light.is_none(), "600 million operations stay whole");
    let small = costs().split(1, (0, 0, 200, 200));
    assert!(
        small.is_none(),
        "a small area of the heavy shader stays whole"
    );
    let thin = costs().split(1, (0, 0, 2_000_000, 3));
    assert_eq!(
        thin.map(|split| split.parts),
        Some(3),
        "a pixel row stays whole"
    );
}

#[test]
fn a_timed_draw_sizes_the_submits_of_the_next_one() {
    let costs = costs();
    let first = costs.split(1, AREA).expect("an unknown draw splits");
    assert_eq!(first.parts, 28, "120 billion operations by 2^32");
    // A part each 25 ms: 700 ms are seven submits of 100 ms.
    draw(
        &first,
        &std::array::from_fn::<_, 28, _>(|at| (25 * (at as u64 + 1), 1)),
    );
    assert_eq!(parts(&costs), 7, "a submit takes about 100 ms");
    // A shader that was not timed yet has the pace of the device.
    costs.note_shader(3, HEAVY);
    assert_eq!(
        costs.split(3, AREA).map(|split| split.parts),
        Some(7),
        "the device's pace"
    );
}

#[test]
fn the_next_launch_starts_with_the_pace_of_the_last_one() {
    let (recorder, backend) = (PipelineRecorder::default(), wgpu::Backend::Vulkan);
    recorder.note_fixed("Blit Pipeline", false);
    let costs = DrawCosts::new(recorder.clone());
    costs.note_shader(1, HEAVY);
    let changes = recorder.revision();
    draw(
        &first_of(&costs),
        &std::array::from_fn::<_, 28, _>(|at| (25 * (at as u64 + 1), 1)),
    );
    assert!(
        recorder.revision() > changes,
        "the watcher writes the pace of a launch that draws nothing new"
    );
    let file = merge_visited(&[], &recorder.drawn(), backend).expect("records with a pace");
    let next = PipelineRecorder::default();
    next.resume_pace(decode_visited(&file, backend).pace);
    let costs = DrawCosts::new(next);
    costs.note_shader(1, HEAVY);
    assert_eq!(parts(&costs), 7, "a submit of the first draw takes 100 ms");
}

#[test]
fn a_slow_device_gets_smaller_submits() {
    let costs = costs();
    let first = costs.split(1, AREA).expect("an unknown draw splits");
    draw(
        &first,
        &std::array::from_fn::<_, 28, _>(|at| (400 * (at as u64 + 1), 1)),
    );
    assert_eq!(parts(&costs), 112, "11.2 s in submits of 100 ms");
}

#[test]
fn a_draw_that_proves_fast_stays_whole_and_a_late_poll_proves_nothing() {
    let costs = costs();
    let first = costs.split(1, AREA).expect("an unknown draw splits");
    draw(&first, &[(30_000, 28)]);
    assert_eq!(parts(&costs), 28, "one poll half a minute later");
    // The queue's own polls found ten parts within the submits. The next
    // frame came late.
    draw(&first_of(&costs), &[(1, 10), (30_000, 18)]);
    assert_eq!(parts(&costs), 28, "the draw may have ended long before");
    draw(&first_of(&costs), &[(16, 28)]);
    assert_eq!(parts(&costs), 1, "the whole draw took 16 ms at most");
}

fn first_of(costs: &DrawCosts) -> DrawSplit {
    costs.split(1, AREA).expect("the draw still splits")
}
