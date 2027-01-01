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
            .map(|op| op.z_index())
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
        .map(|op| match op.kind() {
            DrawOpKind::Run(index) => view.run(index).bounds.x,
            other => panic!("only runs were pushed, not {other:?}"),
        })
        .collect()
}

fn shadow_draw(shapes: Option<RunDraw>, post_blur_cutouts: Option<RunDraw>) -> ShadowDraw {
    ShadowDraw {
        owner: None,
        shapes,
        post_blur_cutouts,
        texts: Vec::new(),
        blur_radius: 4.0,
        opacity: 1.0,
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

fn shaped_text_draw(content: &str) -> TextDraw {
    let style = cranpose_ui::TextStyle::default();
    let annotated = cranpose_ui::text::shared_plain_annotated_string(content);
    let layout = cranpose_ui::AppContext::new().enter(|| {
        let fonts = cranpose_render_common::text_fonts::TextFonts::from_fonts_or_default(&[]);
        cranpose_ui::text::set_text_fonts(fonts.resolver());
        cranpose_ui::text::prepare_text_layout(
            &annotated,
            &style,
            cranpose_ui::text::TextLayoutOptions::default(),
            None,
        )
        .layout
        .clone()
    });
    let text = crate::scene::DrawnText::of(
        cranpose_ui::text::shared_plain_render_string(content),
        &style,
        Default::default(),
    );
    let init = crate::scene::TextDrawInit {
        node_id: cranpose_core::NodeId(1),
        rect: rect(0.0, 0.0, 80.0, 20.0),
        snap_anchor: None,
        text,
        layout,
        color: Color::WHITE,
        layer_paint: cranpose_render_common::layer_paint::LayerPaint::NONE,
        text_style: Default::default(),
        font_size: 14.0,
        scale: 1.0,
        clip: None,
    };
    TextDraw::new(init)
}

fn recorded_run(count: usize) -> RunDraw {
    let primitives: Vec<_> = (0..count)
        .map(|index| loose_rect(index as f32 * 12.0))
        .collect();
    let recording = CommandRecording::from_primitives(primitives);
    RunDraw::of(
        &recording,
        None,
        recording.all_segments(),
        Placement::at(Point::default(), None, None),
    )
}

#[test]
fn scene_counts_track_glyphs_and_shape_records_across_save_and_restore() {
    let hello = shaped_text_draw("hello");
    let world = shaped_text_draw("world!");
    let deep = shaped_text_draw("deep");
    let hello_glyphs = hello.layout.glyph_count();
    let world_glyphs = world.layout.glyph_count();
    let deep_glyphs = deep.layout.glyph_count();
    assert!(hello_glyphs > 0 && world_glyphs > 0 && deep_glyphs > 0);

    let mut scenes = FrameScenes::default();
    let mut root = scenes.open_root();
    let placement = Placement::at(Point::default(), None, None);
    root.bank().push_loose(loose_rect(0.0), placement.clone());
    root.bank().push_loose(loose_rect(12.0), placement);
    root.bank().push_run(recorded_run(3));
    root.bank().push_text(hello.clone());
    root.bank().push_shadow_draw(ShadowDraw {
        owner: None,
        shapes: Some(recorded_run(2)),
        post_blur_cutouts: None,
        texts: vec![world.clone()],
        blur_radius: 0.0,
        opacity: 1.0,
        clip: None,
        rounded_clip: None,
        z_index: 0,
    });
    // Blurred shadows rasterize to a surface and do not add inline records or glyphs.
    root.bank().push_shadow_draw(ShadowDraw {
        owner: None,
        shapes: Some(recorded_run(5)),
        post_blur_cutouts: None,
        texts: vec![hello],
        blur_radius: 4.0,
        opacity: 1.0,
        clip: None,
        rounded_clip: None,
        z_index: 0,
    });
    let root_layer = root.close();

    let expected_records = 2 + 3 + 2;
    let expected_glyphs = hello_glyphs + world_glyphs;
    let view = scenes.view(root_layer);
    assert_eq!(view.shape_record_count(), expected_records);
    assert_eq!(view.glyph_count(), expected_glyphs);

    scenes.save();
    let mut extra = scenes.open_root();
    extra.bank().push_run(recorded_run(4));
    extra.bank().push_text(world);
    let mut child = extra.open_child();
    child.bank().push_run(recorded_run(6));
    child.bank().push_text(deep.clone());
    let child_layer = child.close();
    let extra_layer = extra.close();
    assert_eq!(scenes.view(extra_layer).shape_record_count(), 4);
    assert_eq!(scenes.view(extra_layer).glyph_count(), world_glyphs);
    assert_eq!(scenes.view(child_layer).shape_record_count(), 6);
    assert_eq!(scenes.view(child_layer).glyph_count(), deep_glyphs);

    scenes.restore();
    assert_eq!(
        scenes.view(root_layer).shape_record_count(),
        expected_records
    );
    assert_eq!(scenes.view(root_layer).glyph_count(), expected_glyphs);

    let mut after = scenes.open_root();
    after.bank().push_run(recorded_run(1));
    after.bank().push_text(deep);
    let after_layer = after.close();
    assert_eq!(scenes.view(after_layer).shape_record_count(), 1);
    assert_eq!(scenes.view(after_layer).glyph_count(), deep_glyphs);
}
