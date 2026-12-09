use std::sync::Arc;

use cranpose_ui_graphics::{Brush, Color, CommandRecording, DrawPrimitive, Point, Rect};

use super::*;
use crate::{
    scene::{DrawOpKind, Placement},
    scenes::FrameScenes,
};

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn loose_rect(x: f32) -> DrawPrimitive {
    DrawPrimitive::Rect {
        rect: rect(x, 0.0, 10.0, 10.0),
        brush: Brush::solid(Color::WHITE),
        stroke: None,
    }
}

#[test]
fn loose_primitives_under_one_placement_share_a_run_and_close_before_anything_else() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let placement = Placement::at(Point::new(5.0, 5.0), None, None);
    scene.bank().push_loose(loose_rect(0.0), placement.clone());
    scene.bank().push_loose(loose_rect(20.0), placement);
    assert!(scene.runs().is_empty());
    let z = scene.bank().next_z();
    assert_eq!(scene.runs().len(), 1);
    assert_eq!(z, 1);
    assert_eq!(scene.runs()[0].record_count(), 2);
    assert_eq!(scene.runs()[0].bounds, rect(5.0, 5.0, 30.0, 10.0));
    scene.bank().push_loose(
        loose_rect(40.0),
        Placement::at(Point::default(), None, None),
    );
    scene.bank().push_loose(
        loose_rect(60.0),
        Placement::at(Point::default(), None, Some(rect(0.0, 0.0, 1.0, 1.0))),
    );
    let layer = scene.close();
    let view = scenes.view(layer);
    assert_eq!(view.runs().len(), 3);
    assert_eq!(
        view.draw_ops()
            .iter()
            .map(|op| op.z_index)
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
}

#[test]
fn a_run_pushed_after_loose_primitives_draws_above_them() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    scene
        .bank()
        .push_loose(loose_rect(0.0), Placement::at(Point::default(), None, None));
    let recording = CommandRecording::from_primitives(vec![loose_rect(1.0)]);
    scene.bank().push_run(RunDraw::of(
        &recording,
        None,
        recording.all_segments(),
        Placement::at(Point::default(), None, None),
    ));
    let layer = scene.close();
    let view = scenes.view(layer);
    assert_eq!(view.runs().len(), 2);
    let runs: Vec<_> = view.runs().iter().map(|run| run.bounds.x).collect();
    assert_eq!(drawn_run_xs(view), runs);
}

// The left edge of each run the layer's draw ops draw, in z order.
fn drawn_run_xs(view: SceneView<'_>) -> Vec<f32> {
    view.draw_ops()
        .iter()
        .map(|op| match op.kind {
            DrawOpKind::Run(index) => view.run(index).bounds.x,
            other => panic!("only runs were pushed, not {other:?}"),
        })
        .collect()
}

// Layers opened beneath another write their draws after the draws of the
// layers opened before them. The layer above takes draws again once each
// closes: every layer reads back its own draws, its draw ops naming them.
#[test]
fn child_layers_written_between_draws_keep_each_layer_its_own_draws() {
    let placement = || Placement::at(Point::default(), None, None);
    let mut scenes = FrameScenes::default();
    let mut root = scenes.open_root();
    root.bank().push_loose(loose_rect(0.0), placement());
    root.bank().flush_loose();
    let mut first = root.open_child();
    first.bank().push_loose(loose_rect(30.0), placement());
    let first = first.close();
    root.bank().push_loose(loose_rect(60.0), placement());
    root.bank().flush_loose();
    let mut second = root.open_child();
    second.bank().push_loose(loose_rect(90.0), placement());
    let second = second.close();
    let root = root.close();
    let xs = |layer| {
        let view = scenes.view(layer);
        let xs: Vec<_> = view.runs().iter().map(|run| run.bounds.x).collect();
        (xs, drawn_run_xs(view))
    };
    assert_eq!(xs(root), (vec![0.0, 60.0], vec![0.0, 60.0]));
    assert_eq!(xs(first), (vec![30.0], vec![30.0]));
    assert_eq!(xs(second), (vec![90.0], vec![90.0]));
}

fn shadow_draw(shapes: Option<RunDraw>, post_blur_cutouts: Option<RunDraw>) -> ShadowDraw {
    ShadowDraw {
        shapes,
        post_blur_cutouts,
        texts: Vec::new(),
        blur_radius: 4.0,
        clip: None,
        rounded_clip: None,
        z_index: 0,
    }
}

// The scenes take back the recorders of the shadows a frame drew, cleared,
// for the shadows of later frames: a run something else keeps draws what it
// recorded, and a recorder taken again records from nothing.
#[test]
fn a_kept_shadow_run_keeps_its_records_while_the_scenes_reuse_shadow_recorders() {
    let placement = Placement::at(Point::default(), None, None);
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let mut caster = scene.bank().take_shadow_recorder();
    Arc::make_mut(&mut caster).push_primitive(loose_rect(0.0));
    let caster = RunDraw::whole(caster, placement.clone()).expect("the caster recorded");
    let kept = caster.clone();
    let fingerprint = kept.recorder.fingerprint();
    let mut cutout = scene.bank().take_shadow_recorder();
    Arc::make_mut(&mut cutout).push_primitive(loose_rect(20.0));
    scene.bank().push_shadow_draw(shadow_draw(
        Some(caster),
        RunDraw::whole(cutout, placement.clone()),
    ));
    scene.close();
    scenes.clear();

    let mut scene = scenes.open_root();
    let mut recycled = scene.bank().take_shadow_recorder();
    assert!(recycled.is_empty());
    assert_eq!(recycled.bounds(), None);
    Arc::make_mut(&mut recycled).push_primitive(loose_rect(80.0));
    let replacement = RunDraw::whole(recycled, placement).expect("the replacement recorded");
    assert_eq!(replacement.record_count(), 1);
    assert_eq!(replacement.bounds, rect(80.0, 0.0, 10.0, 10.0));
    assert_eq!(kept.record_count(), 1);
    assert_eq!(kept.bounds, rect(0.0, 0.0, 10.0, 10.0));
    assert_eq!(kept.recorder.fingerprint(), fingerprint);
}
