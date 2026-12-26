use std::ops::Range;

use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, DrawPrimitive, Point, Rect, ShapeRecorder, Stroke, Trapezoid,
};

fn rect(x: f32) -> Rect {
    Rect {
        x,
        y: 4.0,
        width: 20.0,
        height: 10.0,
    }
}

// The shapes of eight runs, one recorded after another: lines and arcs keep
// their arguments beside their records, a slice of a path its sides, and the
// gradients paint with brushes of the recorder's tables.
fn runs() -> Vec<DrawPrimitive> {
    vec![
        DrawPrimitive::Rect {
            rect: rect(0.0),
            brush: Brush::solid(Color::RED),
            stroke: None,
        },
        DrawPrimitive::Line {
            rect: rect(10.0),
            brush: Brush::solid(Color::BLUE),
            start: Point::new(10.0, 4.0),
            end: Point::new(30.0, 14.0),
            stroke: Stroke::new(2.0),
        },
        DrawPrimitive::Rect {
            rect: rect(20.0),
            brush: Brush::linear_gradient(vec![Color::RED, Color::GREEN]),
            stroke: None,
        },
        DrawPrimitive::Arc {
            rect: rect(30.0),
            brush: Brush::solid(Color::GREEN),
            center: Point::new(40.0, 9.0),
            radius: 5.0,
            start_angle: 0.5,
            sweep_angle: 2.0,
            stroke: Some(Stroke::new(1.5)),
            inner_radius: 0.0,
        },
        DrawPrimitive::RoundRect {
            rect: rect(40.0),
            brush: Brush::solid(Color::BLUE),
            radii: CornerRadii::uniform(3.0),
            stroke: None,
        },
        DrawPrimitive::Arc {
            rect: rect(50.0),
            brush: Brush::solid(Color::BLUE),
            center: Point::new(60.0, 9.0),
            radius: 3.0,
            start_angle: 2.0,
            sweep_angle: 1.0,
            stroke: None,
            inner_radius: 1.0,
        },
        slice(
            60.0,
            Brush::linear_gradient(vec![Color::GREEN, Color::BLUE]),
        ),
        slice(70.0, Brush::solid(Color::RED)),
    ]
}

// One slice of a path fill.
fn slice(x: f32, brush: Brush) -> DrawPrimitive {
    DrawPrimitive::Trapezoid {
        rect: rect(x),
        brush,
        trapezoid: Trapezoid {
            left: x,
            right: x + 20.0,
            top: [4.0, 6.0],
            bottom: [14.0, 11.0],
            open_left: true,
            open_right: true,
        },
    }
}

// Records each primitive as a run of its own, and returns the segments of
// each run with the primitives the recorder gives back for it.
fn recorded(recorder: &mut ShapeRecorder) -> Vec<(Range<u32>, Vec<DrawPrimitive>)> {
    runs()
        .into_iter()
        .map(|primitive| {
            let start = recorder.all_segments().end;
            recorder.push_primitive(primitive);
            recorder.end_segment();
            let segments = start..recorder.all_segments().end;
            let drawn = recorder.shape_primitives_in(&segments).collect();
            (segments, drawn)
        })
        .collect()
}

// Keeps the runs at `kept` and checks that each draws what it drew before
// from the segments that follow the runs kept before it.
fn keep(kept: &[usize]) -> ShapeRecorder {
    let mut recorder = ShapeRecorder::default();
    let runs = recorded(&mut recorder);
    recorder.keep_segments(|segment| kept.iter().any(|&index| runs[index].0.contains(&segment)));
    let mut start = 0;
    for &index in kept {
        let (segments, drawn) = &runs[index];
        let moved = start..start + (segments.end - segments.start);
        assert_eq!(
            recorder.shape_primitives_in(&moved).collect::<Vec<_>>(),
            *drawn,
            "run {index} draws what it drew"
        );
        start = moved.end;
    }
    assert_eq!(recorder.all_segments(), 0..start, "only the kept runs stay");
    recorder
}

#[test]
fn kept_runs_draw_what_they_drew_before() {
    keep(&[1, 3, 4]);
}

#[test]
fn a_kept_gradient_draws_what_it_drew_before() {
    keep(&[0, 2, 3]);
}

#[test]
fn kept_paths_draw_what_they_drew_before() {
    keep(&[1, 6]);
    keep(&[2, 7]);
}

#[test]
fn a_run_taken_from_another_recorder_draws_what_it_drew_there() {
    let mut source = ShapeRecorder::default();
    let runs = recorded(&mut source);
    let mut recorder = ShapeRecorder::default();
    // Its brush stands where the tables of the source hold another one.
    let brush = Brush::linear_gradient(vec![Color::WHITE, Color::RED]);
    recorder.push_primitive(slice(0.0, brush));
    recorder.end_segment();
    for (index, (segments, drawn)) in runs.iter().enumerate() {
        let start = recorder.all_segments().end;
        recorder.push_shapes_of(&source, segments);
        recorder.end_segment();
        let taken = start..recorder.all_segments().end;
        assert_eq!(
            recorder.shape_primitives_in(&taken).collect::<Vec<_>>(),
            *drawn,
            "run {index} draws what it drew"
        );
    }
}

#[test]
fn a_run_recorded_after_a_keep_starts_a_segment_of_its_own() {
    let mut recorder = keep(&[4]);
    let start = recorder.all_segments().end;
    recorder.push_primitive(runs().remove(4));
    assert_eq!(
        recorder.shape_count_in(&(start..recorder.all_segments().end)),
        1,
        "the new shape does not join the kept run"
    );
}

#[test]
fn a_shape_recorded_after_a_truncation_takes_the_place_of_the_dropped_ones() {
    let mut recorder = ShapeRecorder::default();
    let runs = recorded(&mut recorder);
    let cut = runs[3].0.start;
    recorder.truncate_segments(cut);
    for (index, (segments, drawn)) in runs[..3].iter().enumerate() {
        assert_eq!(
            recorder.shape_primitives_in(segments).collect::<Vec<_>>(),
            *drawn,
            "run {index} draws what it drew"
        );
    }
    assert_eq!(recorder.all_segments(), 0..cut, "the later runs went");

    let arc = DrawPrimitive::Arc {
        rect: rect(50.0),
        brush: Brush::solid(Color::RED),
        center: Point::new(60.0, 9.0),
        radius: 4.0,
        start_angle: 1.0,
        sweep_angle: 1.5,
        stroke: Some(Stroke::new(1.0)),
        inner_radius: 0.0,
    };
    let mut alone = ShapeRecorder::default();
    alone.push_primitive(arc.clone());
    recorder.push_primitive(arc);
    assert_eq!(
        recorder
            .shape_primitives_in(&(cut..recorder.all_segments().end))
            .collect::<Vec<_>>(),
        alone
            .shape_primitives_in(&alone.all_segments())
            .collect::<Vec<_>>(),
        "the new arc reads its own arguments"
    );
}
