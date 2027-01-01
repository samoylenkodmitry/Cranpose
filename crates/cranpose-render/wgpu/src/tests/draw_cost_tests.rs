use std::time::Duration;

use cranpose_shader_passes::{DrawCosts, EstimatedDrawCosts, TimedDraw};

use super::{HeavyDraws, PipelineRecorder};
use crate::pipeline_records::{decode_visited, merge_visited};

const AREA: (u32, u32, u32, u32) = (40, 100, 2000, 1000);
const HEAVY: u64 = 60_000;

fn heavy_draws(recorder: PipelineRecorder) -> HeavyDraws {
    let mut draws = HeavyDraws::new(recorder);
    draws.note_shader(1, Some(HEAVY));
    draws
}

#[test]
fn a_draw_splits_into_rows_that_cover_its_area_once() {
    let draws = heavy_draws(PipelineRecorder::default());
    let split = draws.split(1, AREA).expect("120 billion operations split");
    let mut next = AREA.1;
    for (x, y, width, height) in (0..split.parts).map(|part| split.rows(part)) {
        assert_eq!((x, y, width), (AREA.0, next, AREA.2), "a row of the area");
        assert!(height > 0, "an empty row at {y}");
        next += height;
    }
    assert_eq!(next, AREA.1 + AREA.3, "the rows end with the area");
    let small = draws.split(1, (0, 0, 200, 200));
    assert!(small.is_none(), "a small area stays whole");
}

#[test]
fn the_records_carry_what_a_launch_learned_to_the_next_one() {
    let backend = wgpu::Backend::Vulkan;
    let costs = EstimatedDrawCosts::default();
    costs.note_shader(1, HEAVY);
    let size = (AREA.2, AREA.3);
    let done = vec![Duration::from_millis(16); costs.submits(1, size) as usize];
    let fast = costs.learn(TimedDraw {
        source: 1,
        size,
        done: &done,
    });
    let recorder = PipelineRecorder::default();
    recorder.note_fixed("Blit Pipeline", false);
    let changes = recorder.revision();
    recorder.note_draw_costs(fast.expect("the whole draw took 16 ms"));
    assert!(
        recorder.revision() > changes,
        "the watcher writes what a launch learned that draws nothing new"
    );
    let file = merge_visited(&[], &recorder.drawn(), backend).expect("the records");
    let learned = decode_visited(&file, backend).draw_costs;
    let first = heavy_draws(PipelineRecorder::default());
    assert!(first.split(1, AREA).is_some(), "a launch without records");
    first.resume(learned.clone());
    assert!(first.split(1, AREA).is_none(), "records after a draw");
    let next = PipelineRecorder::default();
    next.drawn().draw_costs = learned;
    let next = heavy_draws(next);
    assert!(next.split(1, AREA).is_none(), "records before a draw");
}
