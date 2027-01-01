use std::rc::Rc;

use cranpose_render_common::graph::{
    DrawCommandId, DrawRunNode, LayerNode, PrimitivePhase, RenderNode,
};
use cranpose_ui_graphics::{
    ArcRecordArgs, BlendMode, Brush, Color, CommandRecording, DrawPlacement, DrawScope,
    DrawScopeDefault, Point, Rect, Size, normalized_band,
};

use crate::support;

const SIDE: u32 = 256;
const COLUMNS: usize = 16;
const RECORDS: usize = COLUMNS * COLUMNS;

fn rotating_arcs(angle: f32, color: Color) -> LayerNode {
    let mut scope_recording = CommandRecording::default();
    let mut scope =
        DrawScopeDefault::new(Size::new(SIDE as f32, SIDE as f32), &mut scope_recording);
    let cell = SIDE as f32 / COLUMNS as f32;
    for index in 0..RECORDS {
        scope.draw_annular_sector(
            Brush::solid(color),
            Point::new(
                (index % COLUMNS) as f32 * cell + cell * 0.5,
                (index / COLUMNS) as f32 * cell + cell * 0.5,
            ),
            cell * 0.2,
            cell * 0.4,
            angle,
            1.5,
        );
    }
    scope.finish();
    recording_graph(scope_recording, SIDE)
}

fn recording_graph(recording: CommandRecording, side: u32) -> LayerNode {
    let recording = Rc::new(recording);
    let segments = recording.all_segments();
    LayerNode {
        node_id: Some(support::STORED_RUN_NODE),
        size: Size::new(side as f32, side as f32),
        children: vec![RenderNode::DrawRun(DrawRunNode::for_command_shared(
            PrimitivePhase::BeforeChildren,
            Some(DrawCommandId {
                node_id: support::STORED_RUN_NODE,
                command_index: 0,
                placement: DrawPlacement::Behind,
            }),
            recording,
            segments,
        ))],
        ..LayerNode::default()
    }
}

fn large_arc_run(count: usize, phase: usize, scope_recorded: bool) -> LayerNode {
    const COLUMNS: usize = 104;
    const CELL: f32 = 5.0;
    let mut scope_recording = CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(520.0, 520.0), &mut scope_recording);
    let mut serial_recording = CommandRecording::default();
    let mut serial = serial_recording.record();
    for index in 0..count {
        let brush = Brush::solid(if (index + phase).is_multiple_of(7) {
            Color(0.1, 0.7, 0.3, 1.0)
        } else {
            Color(0.8, 0.3, 0.1, 1.0)
        });
        let center = Point::new(
            (index % COLUMNS) as f32 * CELL + CELL * 0.5,
            (index / COLUMNS) as f32 * CELL + CELL * 0.5,
        );
        let start = phase as f32 * 0.375 + index as f32 * 0.125;
        let sweep = if (index + phase).is_multiple_of(29) {
            0.0
        } else {
            1.5
        };
        if scope_recorded {
            scope.draw_annular_sector(brush, center, 1.0, 2.0, start, sweep);
        } else {
            let args = ArcRecordArgs {
                brush: brush.in_scope(Rect::default()),
                center,
                radius: 2.0,
                start_angle: start,
                sweep_angle: sweep,
                stroke: None,
                inner_radius: 1.0,
                blend_mode: BlendMode::SrcOver,
            };
            let geometry = normalized_band(&args);
            if !geometry.is_degenerate() {
                serial.push_scope_arc(&args, &geometry);
            }
        }
    }
    scope.finish();
    serial.finish();
    recording_graph(
        if scope_recorded {
            scope_recording
        } else {
            serial_recording
        },
        520,
    )
}

#[test]
fn large_rotating_runs_preserve_pixels_when_lengths_change() {
    let mut renderer = support::headless_renderer().expect("headless renderer");
    let frames = [(5_003, 0), (10_007, 1), (4_201, 2), (123, 3), (5_017, 4)];
    let actual: Vec<_> = frames
        .iter()
        .map(|&(count, phase)| {
            support::present_and_read(&mut renderer, 520, 520, &large_arc_run(count, phase, true))
        })
        .collect();
    drop(renderer);
    for ((count, phase), pixels) in frames.into_iter().zip(actual) {
        let mut fresh = support::headless_renderer().expect("fresh renderer");
        let expected =
            support::present_and_read(&mut fresh, 520, 520, &large_arc_run(count, phase, false));
        assert!(
            pixels == expected,
            "draw-scope frame {phase} with {count} inputs differs from fresh serial pixels"
        );
    }
}

#[test]
fn rotating_arcs_upload_motion_and_preserve_changed_pixels() {
    let mut renderer = support::headless_renderer().expect("headless renderer");
    let color = Color(0.8, 0.3, 0.1, 1.0);
    let before = support::present_and_read(&mut renderer, SIDE, SIDE, &rotating_arcs(0.0, color));
    for angle in [0.4, 0.8] {
        support::present_and_read(&mut renderer, SIDE, SIDE, &rotating_arcs(angle, color));
    }
    let after = support::present_and_read(&mut renderer, SIDE, SIDE, &rotating_arcs(1.2, color));
    let stats = renderer.last_frame_stats().expect("frame stats");
    assert!(
        before != after,
        "a changed arc angle must change the picture"
    );
    // A run first drawn from the frame arena gets its own tables on its
    // second frame, and mapped uploads write a second version whole on the
    // frame after that. From the fourth frame on, copied uploads write the
    // last turn's curves into the table the GPU reads in order; mapped
    // uploads write the version the GPU finished with, which missed the last
    // two turns.
    assert!(
        stats.upload_bytes <= (2 * RECORDS * 32 + 4096) as u64,
        "rotation must upload motion without resending unchanged geometry and paint: {} bytes",
        stats.upload_bytes,
    );
    drop(renderer);

    let mut fresh = support::headless_renderer().expect("fresh headless renderer");
    let expected = support::present_and_read(&mut fresh, SIDE, SIDE, &rotating_arcs(1.2, color));
    assert!(
        after == expected,
        "the updated table must match a fresh render"
    );
    let recolored = support::present_and_read(
        &mut fresh,
        SIDE,
        SIDE,
        &rotating_arcs(1.2, Color(0.1, 0.7, 0.3, 1.0)),
    );
    assert!(
        expected != recolored,
        "paint changes must invalidate the geometry and paint column"
    );
}

#[test]
fn arcs_that_changed_most_of_their_tables_upload_motion_once_a_probe_sees_them_turn() {
    let mut renderer = support::headless_renderer().expect("headless renderer");
    let colors = [Color(0.8, 0.3, 0.1, 1.0), Color(0.1, 0.7, 0.3, 1.0)];
    let mut upload = |frame: usize, color: Color| {
        support::present_and_read(
            &mut renderer,
            SIDE,
            SIDE,
            &rotating_arcs(frame as f32 * 0.4, color),
        );
        renderer
            .last_frame_stats()
            .expect("frame stats")
            .upload_bytes
    };
    // Turned and recolored each frame, the arcs change most of their tables.
    for frame in 0..4 {
        upload(frame, colors[frame % 2]);
    }
    // Turned only, they change little, but a run that changed most of its
    // tables frame after frame draws from the frame arena, whole, until a
    // frame that measures it again moves it to its own tables.
    let uploads: Vec<u64> = (4..48).map(|frame| upload(frame, colors[1])).collect();
    let motion = (2 * RECORDS * 32 + 4096) as u64;
    assert!(
        uploads[..2].iter().all(|&bytes| bytes > motion),
        "arcs that changed most of their tables keep the arena: {uploads:?}"
    );
    assert!(
        uploads[uploads.len() - 4..]
            .iter()
            .all(|&bytes| bytes <= motion),
        "turning arcs upload only their motion once measured again: {uploads:?}"
    );
}
