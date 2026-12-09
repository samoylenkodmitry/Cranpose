use std::rc::Rc;

use cranpose_render_common::layer_shadow::{ShadowLight, layer_shadow_geometry};
use cranpose_ui::{
    Size, TextLayoutOptions,
    text::{TextDecoration, TextMotion},
};
use cranpose_ui_graphics::{LayerShape, RoundedCornerShape, ShapeRecorder};

use super::{shadows::record_shadow_caster, *};
use crate::scenes::{FrameScenes, SceneBank, SceneWriter};

#[test]
fn shadow_casters_preserve_the_requested_cutout_blend() {
    let mut recorder = Arc::new(ShapeRecorder::default());
    let primitive = DrawPrimitive::Rect {
        rect: Rect {
            x: 2.0,
            y: 3.0,
            width: 8.0,
            height: 9.0,
        },
        brush: Brush::solid(Color::WHITE),
        stroke: None,
    };
    assert!(record_shadow_caster(
        &mut recorder,
        &primitive,
        &GraphicsLayer::default(),
        BlendMode::DstOut,
    ));
    assert_eq!(recorder.tables().segments.len(), 1);
    assert_eq!(recorder.tables().segments[0].blend, BlendMode::DstOut);
    assert_eq!(
        recorder.tables().shapes.get(0).unwrap().blend_mode(),
        BlendMode::DstOut
    );
}

// Runs `block` in an app context whose text lays out with the font a
// renderer without app fonts draws with.
fn with_test_app_context<R>(block: impl FnOnce() -> R) -> R {
    cranpose_ui::AppContext::new().enter(|| {
        cranpose_ui::text::set_text_fonts(
            cranpose_render_common::text_fonts::TextFonts::from_fonts_or_default(&[]).resolver(),
        );
        block()
    })
}

fn prepare_text_layout_for_test(
    text: &AnnotatedString,
    style: &TextStyle,
    options: TextLayoutOptions,
    max_width: Option<f32>,
) -> Rc<cranpose_ui::text::PreparedTextLayout> {
    with_test_app_context(|| prepare_text_layout(text, style, options, max_width))
}

fn measure_text_for_test(text: &AnnotatedString, style: &TextStyle) -> cranpose_ui::TextMetrics {
    with_test_app_context(|| measure_text(text, style))
}

fn text_node(
    node_id: NodeId,
    text: &AnnotatedString,
    text_style: &TextStyle,
    font_size: f32,
    layout_options: TextLayoutOptions,
) -> TextPrimitiveNode {
    let prepared = prepare_text_layout_for_test(text, text_style, layout_options, None);
    TextPrimitiveNode {
        node_id,
        rect: Rect::EMPTY,
        render_text: prepared.render_text(),
        layout: prepared.layout.clone(),
        text_style: Arc::new(text_style.clone()),
        font_size,
        overflow: layout_options.overflow,
        clip: None,
        paint: Default::default(),
    }
}

fn placement(
    bounds: Rect,
    text_rect: Rect,
    layer: &GraphicsLayer,
    clip: Option<Rect>,
) -> TextPlacement<'_> {
    TextPlacement {
        bounds,
        text_rect,
        layer,
        clip,
        snap_anchor: None,
    }
}

fn push_text_style_draws_for_test(
    scene: &mut SceneBank,
    node: &TextPrimitiveNode,
    placement: TextPlacement<'_>,
) {
    with_test_app_context(|| {
        push_text_style_draws(scene, node, placement);
    });
}

/// Every recorded shape of the scene with the placement it draws
/// under, the open loose run closed first.
fn shape_records(
    scene: &mut SceneWriter<'_>,
) -> Vec<(cranpose_ui_graphics::ShapeRecord, Placement)> {
    scene.bank().flush_loose();
    scene
        .runs()
        .iter()
        .flat_map(|run| {
            run.tables()
                .shapes
                .iter()
                .map(move |record| (record, run.placement.clone()))
        })
        .collect()
}

fn record_rect(entry: &(cranpose_ui_graphics::ShapeRecord, Placement)) -> Rect {
    entry.1.translated_bounds(entry.0.stored_rect())
}

fn scene_bounds_for_test(scene: &mut SceneWriter<'_>) -> Option<Rect> {
    scene.bank().flush_loose();
    let mut bounds = None;
    for run in scene.runs() {
        bounds = union_rect(bounds, run.bounds);
    }
    for image in scene.images() {
        bounds = union_rect(bounds, image.rect);
    }
    for text in scene.texts() {
        bounds = union_rect(bounds, text.rect);
    }
    for shadow in scene.shadow_draws() {
        let mut shadow_bounds = None;
        if let Some(run) = &shadow.shapes {
            shadow_bounds = union_rect(shadow_bounds, run.bounds);
        }
        for text in &shadow.texts {
            shadow_bounds = union_rect(shadow_bounds, text.rect);
        }
        if let Some(shadow_bounds) = shadow_bounds {
            let shadow_bounds =
                expand_blurred_rect(shadow_bounds, shadow.blur_radius, 1.0, shadow.clip);
            if let Some(shadow_bounds) = shadow_bounds {
                bounds = union_rect(bounds, shadow_bounds);
            }
        }
    }
    for layer in scene.effect_layers() {
        bounds = union_rect(bounds, layer.rect);
    }
    for layer in scene.backdrop_layers() {
        bounds = union_rect(bounds, layer.rect);
    }
    bounds
}

#[test]
fn a_layer_shadow_draws_skias_ambient_then_spot_pass() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let layer = GraphicsLayer {
        shadow_elevation: 10.0,
        ambient_shadow_color: Color(0.2, 0.3, 0.4, 0.8),
        spot_shadow_color: Color(0.7, 0.6, 0.5, 0.9),
        shape: LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
        ..Default::default()
    };
    let bounds = Rect {
        x: 20.0,
        y: 30.0,
        width: 40.0,
        height: 24.0,
    };

    let light = ShadowLight::for_window(200.0, 200.0, 1.0, 1.0);
    push_layer_shadow(scene.bank(), &layer, bounds, bounds, None, light);

    let geometry = layer_shadow_geometry(
        &layer,
        bounds,
        Some(RoundedCornerShape::uniform(8.0)),
        light,
    );
    let drawn: Vec<_> = scene
        .rrect_shadows()
        .iter()
        .map(|draw| (draw.shadow, draw.color))
        .collect();
    assert_eq!(drawn, geometry.passes().collect::<Vec<_>>());
    assert!(
        scene.shadow_draws().is_empty(),
        "an elevation shadow takes no blurred surface"
    );
}

#[test]
fn graphics_layer_clip_is_not_reused_for_shadow_clip() {
    let bounds = Rect {
        x: 10.0,
        y: 20.0,
        width: 30.0,
        height: 18.0,
    };
    let content_clip = resolve_clip(None, Some(bounds));
    let shadow_clip = resolve_clip(None, None);
    assert_eq!(content_clip, Some(bounds));
    assert_eq!(
        shadow_clip, None,
        "graphics-layer clip should not clip layer shadow geometry"
    );
}

#[test]
fn clip_to_bounds_clips_shadow_and_content() {
    let parent = Rect {
        x: 0.0,
        y: 0.0,
        width: 40.0,
        height: 40.0,
    };
    let bounds = Rect {
        x: 20.0,
        y: 20.0,
        width: 30.0,
        height: 30.0,
    };
    let content_clip = resolve_clip(Some(parent), Some(bounds)).expect("content clip");
    let shadow_clip = resolve_clip(Some(parent), Some(bounds)).expect("shadow clip");
    assert_eq!(content_clip, shadow_clip);
    assert_eq!(
        content_clip,
        Rect {
            x: 20.0,
            y: 20.0,
            width: 20.0,
            height: 20.0,
        }
    );
}

#[test]
fn a_described_layer_with_a_click_handler_is_the_scenes_one_hit_target() {
    let layer = cranpose_render_common::graph::LayerNode {
        node_id: Some(NodeId(7)),
        size: Size::new(40.0, 24.0),
        transform_to_parent: cranpose_render_common::graph::ProjectiveTransform::translation(
            12.0, 8.0,
        ),
        hit_test: Some(cranpose_render_common::graph::HitTestNode {
            handlers: Rc::new(cranpose_ui::collect_slices_from_modifier(
                &cranpose_ui::Modifier::empty().clickable(|_point| {}),
            )),
        }),
        ..Default::default()
    };
    let mut scene = crate::scene::Scene::new();
    scene.describe(&layer);

    assert_eq!(scene.hit_targets().len(), 1);
}

#[test]
fn push_text_style_draws_emits_background_shadow_and_main_text() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            color: Some(Color(0.9, 0.95, 1.0, 1.0)),
            background: Some(Color(0.2, 0.3, 0.52, 0.55)),
            shadow: Some(cranpose_ui::text::Shadow {
                color: Color(0.0, 0.0, 0.0, 0.95),
                offset: Point::new(2.0, 2.0),
                blur_radius: 3.0,
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let rect = Rect {
        x: 8.0,
        y: 10.0,
        width: 180.0,
        height: 28.0,
    };
    let clip = Rect {
        x: 0.0,
        y: 0.0,
        width: 400.0,
        height: 200.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(7),
            &AnnotatedString::from("Decorated shadow text"),
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), Some(clip)),
    );

    let records = shape_records(&mut scene);
    assert_eq!(records.len(), 1, "span background should emit one shape");
    let expected = Color(0.2, 0.3, 0.52, 0.55).srgb_8bit();
    assert_eq!(
        records[0].0.color,
        [expected.0, expected.1, expected.2, expected.3]
    );

    assert_eq!(scene.texts().len(), 1, "content text expected");
    assert_eq!(scene.shadow_draws().len(), 1, "shadow draw expected");
    assert_eq!(
        scene.shadow_draws()[0].texts.len(),
        1,
        "shadow text expected"
    );
    assert_eq!(
        scene.shadow_draws()[0].texts[0].color,
        Color(0.0, 0.0, 0.0, 0.95).srgb_8bit()
    );
    assert_eq!(
        scene.texts()[0].color,
        Color(0.9, 0.95, 1.0, 1.0).srgb_8bit()
    );
    assert!(scene.shadow_draws()[0].texts[0].rect.x > scene.texts()[0].rect.x);
    assert!(scene.shadow_draws()[0].texts[0].rect.y > scene.texts()[0].rect.y);
    assert!(
        scene.effect_layers().is_empty(),
        "blurred text shadow does not use effect layer"
    );
    assert_eq!(
        scene.shadow_draws()[0].blur_radius,
        3.0,
        "shadow uses blurred shadow draw radius"
    );
}

#[test]
fn push_text_style_draws_hard_shadow_does_not_emit_effect_layer() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            color: Some(Color(0.9, 0.95, 1.0, 1.0)),
            shadow: Some(cranpose_ui::text::Shadow {
                color: Color(0.0, 0.0, 0.0, 0.95),
                offset: Point::new(2.0, 2.0),
                blur_radius: 0.0,
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let rect = Rect {
        x: 8.0,
        y: 10.0,
        width: 180.0,
        height: 28.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(7),
            &AnnotatedString::from("Hard shadow"),
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(scene.texts().len(), 1, "content text expected");
    assert_eq!(scene.shadow_draws().len(), 1, "shadow draw expected");
    assert_eq!(
        scene.shadow_draws()[0].texts.len(),
        1,
        "shadow text expected"
    );
    assert_eq!(
        scene.shadow_draws()[0].blur_radius,
        0.0,
        "hard shadow blur radius"
    );
    assert!(
        scene.effect_layers().is_empty(),
        "hard shadow should not allocate blur effect layer"
    );
}

#[test]
fn estimate_text_style_draw_bounds_matches_scene_emission() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            brush: Some(Brush::linear_gradient_range(
                vec![Color(0.2, 0.9, 1.0, 1.0), Color(1.0, 0.6, 0.4, 1.0)],
                Point::new(0.0, 0.0),
                Point::new(140.0, 0.0),
            )),
            shadow: Some(cranpose_ui::text::Shadow {
                color: Color(0.0, 0.0, 0.0, 0.85),
                offset: Point::new(2.5, 1.5),
                blur_radius: 3.0,
            }),
            text_decoration: Some(TextDecoration::UNDERLINE),
            baseline_shift: Some(cranpose_ui::text::BaselineShift::SUPERSCRIPT),
            ..Default::default()
        },
        paragraph_style: cranpose_ui::ParagraphStyle {
            text_motion: Some(TextMotion::Static),
            ..Default::default()
        },
    };
    let text = AnnotatedString::from("Layer text bounds");
    let rect = Rect {
        x: 8.25,
        y: 12.5,
        width: 180.0,
        height: 30.0,
    };
    let clip = Some(Rect {
        x: 0.0,
        y: 0.0,
        width: 140.0,
        height: 48.0,
    });

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(31),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), clip),
    );

    let estimated = with_test_app_context(|| {
        estimate_text_style_draw_bounds(
            &text_node(
                NodeId(31),
                &text,
                &style,
                14.0,
                TextLayoutOptions::default(),
            ),
            placement(rect, rect, &GraphicsLayer::default(), clip),
        )
    });

    assert_eq!(estimated, scene_bounds_for_test(&mut scene));
}

#[test]
fn push_text_style_draws_emits_decoration_shapes() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            color: Some(Color(0.9, 0.95, 1.0, 1.0)),
            text_decoration: Some(TextDecoration::UNDERLINE.combine(TextDecoration::LINE_THROUGH)),
            ..Default::default()
        },
        ..Default::default()
    };
    let rect = Rect {
        x: 8.0,
        y: 10.0,
        width: 180.0,
        height: 28.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(7),
            &AnnotatedString::from("Decorated"),
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        shape_records(&mut scene).len(),
        2,
        "underline + line-through expected"
    );
    assert_eq!(scene.texts().len(), 1, "main text expected");
}

#[test]
fn push_text_style_draws_preserves_subpixel_decoration_y() {
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            text_decoration: Some(TextDecoration::UNDERLINE),
            ..Default::default()
        },
        ..Default::default()
    };
    let text = AnnotatedString::from("Underlined");
    let base_rect = Rect {
        x: 8.0,
        y: 10.10,
        width: 180.0,
        height: 28.0,
    };
    let shifted_rect = Rect {
        y: 10.45,
        ..base_rect
    };

    let mut base_scenes = FrameScenes::default();

    let mut base_scene = base_scenes.open_root();
    let mut shifted_scenes = FrameScenes::default();
    let mut shifted_scene = shifted_scenes.open_root();
    push_text_style_draws_for_test(
        base_scene.bank(),
        &text_node(
            NodeId(70),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(base_rect, base_rect, &GraphicsLayer::default(), None),
    );
    push_text_style_draws_for_test(
        shifted_scene.bank(),
        &text_node(
            NodeId(71),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(shifted_rect, shifted_rect, &GraphicsLayer::default(), None),
    );

    let base = shape_records(&mut base_scene);
    let shifted = shape_records(&mut shifted_scene);
    assert_eq!(base.len(), 1);
    assert_eq!(shifted.len(), 1);
    let delta = record_rect(&shifted[0]).y - record_rect(&base[0]).y;
    assert!(
        (delta - 0.35).abs() < 0.001,
        "text decoration y must move by the same fractional delta as the text; got {delta}"
    );
}

#[test]
fn push_text_style_draws_emits_multiline_decoration_shapes_per_visual_line() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            text_decoration: Some(TextDecoration::UNDERLINE),
            ..Default::default()
        },
        ..Default::default()
    };
    let text = AnnotatedString::from("One\nTwo\nThree");
    let rect = Rect {
        x: 8.0,
        y: 10.0,
        width: 220.0,
        height: 72.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(22),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    let records = shape_records(&mut scene);
    assert_eq!(records.len(), 3, "one underline per visual line");
    let line_height = measure_text_for_test(&text, &style).line_height.max(1.0);
    let mut ys: Vec<f32> = records.iter().map(|entry| record_rect(entry).y).collect();
    ys.sort_by(f32::total_cmp);
    assert!(ys[1] > ys[0], "second underline should be below first line");
    assert!(ys[2] > ys[1], "third underline should be below second line");
    assert!(
        ((ys[1] - ys[0]) - line_height).abs() <= line_height * 0.35,
        "line 1->2 decoration delta should follow measured line height"
    );
    assert!(
        ((ys[2] - ys[1]) - line_height).abs() <= line_height * 0.35,
        "line 2->3 decoration delta should follow measured line height"
    );
}

#[test]
fn push_text_style_draws_resolves_decoration_brush_with_span_alpha_and_layer_alpha() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle::default();
    let text = AnnotatedString::builder()
        .push_style(cranpose_ui::text::SpanStyle {
            color: Some(Color::RED),
            alpha: Some(0.4),
            text_decoration: Some(TextDecoration::UNDERLINE),
            ..Default::default()
        })
        .append("Tinted")
        .pop()
        .to_annotated_string();
    let rect = Rect {
        x: 8.0,
        y: 10.0,
        width: 180.0,
        height: 28.0,
    };
    let layer = GraphicsLayer {
        alpha: 0.5,
        ..Default::default()
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(23),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &layer, None),
    );

    let records = shape_records(&mut scene);
    assert_eq!(records.len(), 1, "one underline expected");
    let color = records[0].0.color;
    assert!((color[0] - 1.0).abs() < 1e-6);
    assert!(color[1] < 1e-6);
    assert!(color[2] < 1e-6);
    assert!(
        (color[3] - 0.2).abs() < 1e-3,
        "span alpha and layer alpha should both modulate decoration alpha"
    );
}

#[test]
fn push_text_style_draws_baseline_shift_offsets_decoration_y_position() {
    let mut base_scenes = FrameScenes::default();
    let mut base_scene = base_scenes.open_root();
    let mut shifted_scenes = FrameScenes::default();
    let mut shifted_scene = shifted_scenes.open_root();
    let base_style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            text_decoration: Some(TextDecoration::UNDERLINE),
            ..Default::default()
        },
        ..Default::default()
    };
    let shifted_style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            baseline_shift: Some(cranpose_ui::text::BaselineShift::SUPERSCRIPT),
            text_decoration: Some(TextDecoration::UNDERLINE),
            ..Default::default()
        },
        ..Default::default()
    };
    let rect = Rect {
        x: 8.0,
        y: 18.0,
        width: 180.0,
        height: 28.0,
    };
    let text = AnnotatedString::from("Shifted");
    let base_node = text_node(
        NodeId(24),
        &text,
        &base_style,
        14.0,
        TextLayoutOptions::default(),
    );
    let shifted_node = text_node(
        NodeId(25),
        &text,
        &shifted_style,
        14.0,
        TextLayoutOptions::default(),
    );

    push_text_style_draws_for_test(
        base_scene.bank(),
        &base_node,
        placement(rect, rect, &GraphicsLayer::default(), None),
    );
    push_text_style_draws_for_test(
        shifted_scene.bank(),
        &shifted_node,
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    let base = shape_records(&mut base_scene);
    let shifted = shape_records(&mut shifted_scene);
    assert_eq!(base.len(), 1, "base underline expected");
    assert_eq!(shifted.len(), 1, "shifted underline expected");
    // The line grows to hold shifted text, as Android's does: the underline
    // of superscript text sits higher above its line's baseline.
    let below_baseline = |records: &[(cranpose_ui_graphics::ShapeRecord, Placement)],
                          node: &TextPrimitiveNode| {
        record_rect(&records[0]).y - node.layout.line_baseline(0)
    };
    assert!(
        below_baseline(&shifted, &shifted_node) < below_baseline(&base, &base_node),
        "baseline shift should move decoration geometry with shifted text"
    );
}

#[test]
fn push_text_style_draws_applies_baseline_shift() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            color: Some(Color(0.9, 0.95, 1.0, 1.0)),
            baseline_shift: Some(cranpose_ui::text::BaselineShift::SUPERSCRIPT),
            ..Default::default()
        },
        ..Default::default()
    };
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 180.0,
        height: 28.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(7),
            &AnnotatedString::from("Shifted"),
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(scene.texts().len(), 1);
    let layout = &scene.texts()[0].layout;
    let run = layout.glyph_runs(0).next().expect("a run of glyphs");
    assert!(
        run.baseline() < layout.line_baseline(0),
        "superscript baseline shift should move the glyphs up"
    );
}

#[test]
fn push_text_style_draws_non_solid_brush_contract_uses_gpu_shader_mask() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let first_stop = Color(1.0, 0.0, 0.0, 1.0);
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            brush: Some(Brush::linear_gradient_range(
                vec![first_stop, Color(0.0, 0.0, 1.0, 1.0)],
                Point::new(0.0, 0.0),
                Point::new(180.0, 0.0),
            )),
            ..Default::default()
        },
        ..Default::default()
    };
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 180.0,
        height: 28.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(7),
            &AnnotatedString::from("Gradient text"),
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        scene.texts().len(),
        1,
        "gradient text should use raster text mask"
    );
    assert_eq!(
        scene.effect_layers().len(),
        1,
        "gradient text should be wrapped in a shader effect layer"
    );
    assert_eq!(
        scene.images().len(),
        0,
        "gradient text should not fall back to software raster image draws"
    );

    let layer = &scene.effect_layers()[0];
    assert_eq!(layer.z_start + 1, layer.z_end);
    let Some(RenderEffect::Shader { shader }) = layer.effect.as_ref() else {
        panic!("expected runtime shader effect for non-solid brush text");
    };
    let uniforms = shader.uniforms();

    let uniform = |index: usize| uniforms.get(index).copied().unwrap_or(0.0);
    assert!((uniform(0) - 0.0).abs() < f32::EPSILON, "linear brush type");
    assert!(
        (uniform(1) - 2.0).abs() < f32::EPSILON,
        "two gradient stops"
    );

    let stop0_color_index = GPU_TEXT_BRUSH_EFFECT_FIRST_STOP_SLOT * 4;
    let stop1_color_index = (GPU_TEXT_BRUSH_EFFECT_FIRST_STOP_SLOT + 2) * 4;
    assert!(
        uniform(stop0_color_index) > 0.95 && uniform(stop0_color_index + 2) < 0.05,
        "first stop should remain red-dominant in shader uniforms"
    );
    assert!(
        uniform(stop1_color_index + 2) > 0.95 && uniform(stop1_color_index) < 0.05,
        "second stop should remain blue-dominant in shader uniforms"
    );
}

#[test]
fn push_text_style_draws_default_linear_gradient_fill_resolves_infinite_endpoints() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            brush: Some(Brush::linear_gradient(vec![
                Color(0.42, 0.94, 1.0, 1.0),
                Color(1.0, 0.76, 0.54, 1.0),
            ])),
            draw_style: Some(TextDrawStyle::Fill),
            ..Default::default()
        },
        ..Default::default()
    };
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 220.0,
        height: 32.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(13),
            &AnnotatedString::from("Gradient fill"),
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        scene.images().len(),
        0,
        "gradient fill should not route through software image rendering"
    );
    assert_eq!(
        scene.effect_layers().len(),
        1,
        "gradient fill should emit runtime shader effect layer"
    );
    let Some(RenderEffect::Shader { shader }) = scene.effect_layers()[0].effect.as_ref() else {
        panic!("expected runtime shader effect for gradient fill");
    };

    let uniforms = shader.uniforms();
    let uniform = |index: usize| uniforms.get(index).copied().unwrap_or(0.0);
    let start_x = uniform(8);
    let start_y = uniform(9);
    let end_x = uniform(10);
    let end_y = uniform(11);

    assert!(start_x.is_finite() && start_y.is_finite());
    assert!(end_x.is_finite() && end_y.is_finite());
    assert!(end_x > start_x, "x endpoint should span gradient range");
    assert!(end_y > start_y, "y endpoint should span gradient range");
}

#[test]
fn push_text_style_draws_stroke_contract_uses_gpu_shader_mask() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            draw_style: Some(TextDrawStyle::Stroke { width: 5.0 }),
            ..Default::default()
        },
        ..Default::default()
    };
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 180.0,
        height: 32.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(8),
            &AnnotatedString::from("Stroke text"),
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        scene.texts().len(),
        1,
        "stroke should emit a glyph mask text draw"
    );
    assert_eq!(
        scene.effect_layers().len(),
        1,
        "stroke should route through runtime shader effect layer"
    );
    assert_eq!(
        scene.images().len(),
        0,
        "stroke should not render via software image fallback"
    );
    let Some(RenderEffect::Shader { shader }) = scene.effect_layers()[0].effect.as_ref() else {
        panic!("expected runtime shader effect for stroke text");
    };
    let uniforms = shader.uniforms();
    let uniform = |index: usize| uniforms.get(index).copied().unwrap_or(0.0);
    let material_slot = GPU_TEXT_BRUSH_EFFECT_MATERIAL_SLOT * 4;
    assert_eq!(
        uniform(material_slot),
        GPU_TEXT_DRAW_MODE_STROKE,
        "stroke path should set stroke draw mode in shader uniforms"
    );
    assert!(
        (uniform(material_slot + 1) - 5.0).abs() < f32::EPSILON,
        "stroke width should be packed into shader uniforms"
    );
    let expected_padding = stroke_effect_padding_local(5.0);
    assert!(
        (uniform(material_slot + 2) - expected_padding).abs() < f32::EPSILON,
        "stroke effect should pack outline padding into shader uniforms"
    );
    let mask_rect = scene.texts()[0].rect;
    assert!(
        (scene.effect_layers()[0].rect.x - (mask_rect.x - expected_padding)).abs() < f32::EPSILON
            && (scene.effect_layers()[0].rect.y - (mask_rect.y - expected_padding)).abs()
                < f32::EPSILON
            && (scene.effect_layers()[0].rect.width - (mask_rect.width + expected_padding * 2.0))
                .abs()
                < f32::EPSILON
            && (scene.effect_layers()[0].rect.height - (mask_rect.height + expected_padding * 2.0))
                .abs()
                < f32::EPSILON,
        "stroke effects should expand effect bounds to avoid outline clipping"
    );
}

#[test]
fn push_text_style_draws_stroke_material_scales_width_with_layer_scale() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            draw_style: Some(TextDrawStyle::Stroke { width: 3.0 }),
            ..Default::default()
        },
        ..Default::default()
    };
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 180.0,
        height: 32.0,
    };
    let scaled_layer = GraphicsLayer {
        scale: 2.0,
        ..Default::default()
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(18),
            &AnnotatedString::from("Scaled stroke"),
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &scaled_layer, None),
    );

    assert_eq!(
        scene.effect_layers().len(),
        1,
        "expected one shader effect layer"
    );
    let Some(RenderEffect::Shader { shader }) = scene.effect_layers()[0].effect.as_ref() else {
        panic!("expected runtime shader effect for scaled stroke");
    };
    let uniforms = shader.uniforms();
    let uniform = |index: usize| uniforms.get(index).copied().unwrap_or(0.0);
    let material_slot = GPU_TEXT_BRUSH_EFFECT_MATERIAL_SLOT * 4;
    assert_eq!(uniform(material_slot), GPU_TEXT_DRAW_MODE_STROKE);
    assert!(
        (uniform(material_slot + 1) - 6.0).abs() < f32::EPSILON,
        "stroke width should scale with graphics layer scale"
    );
    let expected_padding = stroke_effect_padding_local(6.0);
    assert!(
        (uniform(material_slot + 2) - expected_padding).abs() < f32::EPSILON,
        "scaled stroke should update shader padding with scaled width"
    );
    let mask_rect = scene.texts()[0].rect;
    assert!(
        (scene.effect_layers()[0].rect.x - (mask_rect.x - expected_padding)).abs() < f32::EPSILON
            && (scene.effect_layers()[0].rect.y - (mask_rect.y - expected_padding)).abs()
                < f32::EPSILON
            && (scene.effect_layers()[0].rect.width - (mask_rect.width + expected_padding * 2.0))
                .abs()
                < f32::EPSILON
            && (scene.effect_layers()[0].rect.height - (mask_rect.height + expected_padding * 2.0))
                .abs()
                < f32::EPSILON,
        "scaled stroke effects should expand effect bounds by scaled outline padding"
    );
}

#[test]
fn push_text_style_draws_gradient_stroke_contract_uses_gpu_shader_mask() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            brush: Some(Brush::linear_gradient_range(
                vec![Color(0.2, 0.9, 1.0, 1.0), Color(1.0, 0.7, 0.5, 1.0)],
                Point::new(0.0, 0.0),
                Point::new(180.0, 0.0),
            )),
            draw_style: Some(TextDrawStyle::Stroke { width: 2.8 }),
            ..Default::default()
        },
        ..Default::default()
    };
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 220.0,
        height: 32.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(12),
            &AnnotatedString::from("Gradient stroke"),
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        scene.texts().len(),
        1,
        "gradient + stroke should emit a glyph mask text draw"
    );
    assert_eq!(
        scene.effect_layers().len(),
        1,
        "gradient + stroke should emit one runtime shader effect layer"
    );
    assert_eq!(
        scene.images().len(),
        0,
        "gradient + stroke should not use software text image path"
    );
    let Some(RenderEffect::Shader { shader }) = scene.effect_layers()[0].effect.as_ref() else {
        panic!("expected runtime shader effect for gradient stroke");
    };
    let uniforms = shader.uniforms();
    let uniform = |index: usize| uniforms.get(index).copied().unwrap_or(0.0);
    let material_slot = GPU_TEXT_BRUSH_EFFECT_MATERIAL_SLOT * 4;
    assert_eq!(
        uniform(material_slot),
        GPU_TEXT_DRAW_MODE_STROKE,
        "gradient + stroke should keep stroke draw mode"
    );
    let expected_padding = stroke_effect_padding_local(2.8);
    let mask_rect = scene.texts()[0].rect;
    assert!(
        (scene.effect_layers()[0].rect.x - (mask_rect.x - expected_padding)).abs() < f32::EPSILON
            && (scene.effect_layers()[0].rect.y - (mask_rect.y - expected_padding)).abs()
                < f32::EPSILON
            && (scene.effect_layers()[0].rect.width - (mask_rect.width + expected_padding * 2.0))
                .abs()
                < f32::EPSILON
            && (scene.effect_layers()[0].rect.height - (mask_rect.height + expected_padding * 2.0))
                .abs()
                < f32::EPSILON,
        "gradient stroke should also expand effect bounds to preserve edges"
    );
}

#[test]
fn push_text_style_draws_span_gradient_without_paint_override_uses_gpu_shader_mask() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            brush: Some(Brush::linear_gradient_range(
                vec![Color(0.15, 0.9, 1.0, 1.0), Color(1.0, 0.65, 0.45, 1.0)],
                Point::new(0.0, 0.0),
                Point::new(200.0, 0.0),
            )),
            ..Default::default()
        },
        ..Default::default()
    };
    let text = AnnotatedString::builder()
        .append("GPU ")
        .push_style(cranpose_ui::text::SpanStyle {
            font_weight: Some(cranpose_ui::text::FontWeight::BOLD),
            ..Default::default()
        })
        .append("Mask")
        .pop()
        .to_annotated_string();
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 220.0,
        height: 32.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(19),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        scene.images().len(),
        0,
        "span gradient should not use image path"
    );
    assert_eq!(scene.texts().len(), 1, "expected one mask text draw");
    assert_eq!(
        scene.effect_layers().len(),
        1,
        "span gradient without paint overrides should use gpu effect path"
    );
    let mask_text = scene.texts()[0].text.string();
    assert!(
        mask_text
            .span_styles()
            .iter()
            .all(|span| span.item.color.is_none()
                && span.item.brush.is_none()
                && span.item.alpha.is_none()
                && span.item.draw_style.is_none()),
        "mask text span styles should clear paint fields for uniform material sampling"
    );
    assert!(
        mask_text
            .span_styles()
            .iter()
            .any(|span| span.item.font_weight == Some(cranpose_ui::text::FontWeight::BOLD)),
        "mask text should preserve non-paint span styling"
    );
}

// Whether every draw of `texts` holds a span that `check` holds for.
fn each_has_span(
    texts: &[TextDraw],
    check: impl Fn(&cranpose_ui::text::SpanStyle) -> bool,
) -> bool {
    texts.iter().all(|draw| {
        draw.text
            .string()
            .span_styles()
            .iter()
            .any(|span| check(&span.item))
    })
}

#[test]
fn push_text_style_draws_span_gradient_with_paint_override_uses_gpu_shader_mask_batches() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            brush: Some(Brush::linear_gradient_range(
                vec![Color(0.15, 0.9, 1.0, 1.0), Color(1.0, 0.65, 0.45, 1.0)],
                Point::new(0.0, 0.0),
                Point::new(200.0, 0.0),
            )),
            ..Default::default()
        },
        ..Default::default()
    };
    let text = AnnotatedString::builder()
        .append("GPU ")
        .push_style(cranpose_ui::text::SpanStyle {
            color: Some(Color::RED),
            font_weight: Some(cranpose_ui::text::FontWeight::BOLD),
            ..Default::default()
        })
        .append("Mask")
        .pop()
        .to_annotated_string();
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 220.0,
        height: 32.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(20),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    let layer = scene.close();
    let layer = scenes.view(layer);
    let texts = layer.texts();
    assert!(
        layer.images().is_empty(),
        "no software fallback should be used"
    );
    assert!(
        texts.len() >= 2,
        "span paint overrides should split into per-material mask draws"
    );
    assert_eq!(
        texts.len(),
        layer.effect_layers().len(),
        "each mask draw should be wrapped by one runtime shader layer"
    );
    assert!(
        layer
            .effect_layers()
            .iter()
            .all(|layer| layer.z_start + 1 == layer.z_end),
        "each per-span material layer should isolate exactly one mask draw"
    );
    assert!(
        texts
            .iter()
            .all(|draw| draw.color == Color(1.0, 1.0, 1.0, 0.0)),
        "per-material mask draws should default to transparent non-target glyphs"
    );
    assert!(
        texts.iter().all(|draw| draw.text_style.span_style.color
            == Some(Color(1.0, 1.0, 1.0, 0.0))
            && draw.text_style.span_style.brush.is_none()
            && draw.text_style.span_style.alpha.is_none()
            && draw.text_style.span_style.draw_style == Some(TextDrawStyle::Fill)),
        "mask text style should force fill-mode alpha masks for each batch"
    );
    assert!(
        each_has_span(texts, |span| span.color == Some(Color::WHITE)),
        "each batch should include explicit visible-range white mask spans"
    );
    assert!(
        each_has_span(texts, |span| span.font_weight
            == Some(cranpose_ui::text::FontWeight::BOLD)),
        "mask text should preserve non-paint span styling"
    );
    assert!(
        texts.iter().all(|draw| draw
            .text
            .string()
            .span_styles()
            .iter()
            .all(|span| span.item.color != Some(Color::RED))),
        "original span paint overrides should not leak directly into mask attrs"
    );

    let mut brush_kinds = Vec::new();
    for layer in layer.effect_layers() {
        let Some(RenderEffect::Shader { shader }) = layer.effect.as_ref() else {
            panic!("expected runtime shader effect for span material batch");
        };
        brush_kinds.push(shader.uniforms().first().copied().unwrap_or_default());
    }
    assert_eq!(
        brush_kinds,
        vec![GPU_TEXT_BRUSH_KIND_LINEAR, GPU_TEXT_BRUSH_KIND_SOLID],
        "global gradient and span solid override should map to separate shader batches"
    );
}

#[test]
fn push_text_style_draws_adjacent_span_color_overrides_use_direct_path() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle::default();
    let text = AnnotatedString::builder()
        .push_style(cranpose_ui::text::SpanStyle {
            color: Some(Color::RED),
            ..Default::default()
        })
        .append("GP")
        .pop()
        .push_style(cranpose_ui::text::SpanStyle {
            color: Some(Color::RED),
            ..Default::default()
        })
        .append("U!")
        .pop()
        .to_annotated_string();
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 220.0,
        height: 32.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(21),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        scene.images().len(),
        0,
        "no software fallback should be used"
    );
    assert_eq!(scene.texts().len(), 1);
    assert_eq!(
        scene.effect_layers().len(),
        0,
        "solid color spans use software text raster colors, no GPU shader needed"
    );
    assert!(
        scene.texts()[0]
            .text
            .string()
            .span_styles()
            .iter()
            .filter(|span| span.item.color == Some(Color::RED))
            .count()
            >= 1,
        "span colors should be preserved for software text raster rendering"
    );
}

#[test]
fn push_text_style_draws_span_color_override_uses_direct_per_glyph_color() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle::default();
    let text = AnnotatedString::builder()
        .push_style(cranpose_ui::text::SpanStyle {
            color: Some(Color::RED),
            ..Default::default()
        })
        .append("Tint")
        .pop()
        .to_annotated_string();
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 220.0,
        height: 32.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(24),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        scene.images().len(),
        0,
        "no software fallback should be used"
    );
    assert_eq!(scene.texts().len(), 1);
    assert_eq!(
        scene.effect_layers().len(),
        0,
        "solid color span overrides use software text raster colors, no GPU shader needed"
    );
    assert!(
        scene.texts()[0]
            .text
            .string()
            .span_styles()
            .iter()
            .any(|span| span.item.color == Some(Color::RED)),
        "span color should be preserved in the text for software text raster rendering"
    );
}

#[test]
fn push_text_style_draws_span_alpha_override_modulates_gpu_material_alpha() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            color: Some(Color::BLUE),
            ..Default::default()
        },
        ..Default::default()
    };
    let text = AnnotatedString::builder()
        .push_style(cranpose_ui::text::SpanStyle {
            alpha: Some(0.25),
            ..Default::default()
        })
        .append("Fade")
        .pop()
        .to_annotated_string();
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 220.0,
        height: 32.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(25),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        scene.images().len(),
        0,
        "no software fallback should be used"
    );
    assert_eq!(scene.texts().len(), 1);
    assert_eq!(scene.effect_layers().len(), 1);
    let Some(RenderEffect::Shader { shader }) = scene.effect_layers()[0].effect.as_ref() else {
        panic!("expected runtime shader effect for span alpha override");
    };
    let uniforms = shader.uniforms();
    let uniform = |index: usize| uniforms.get(index).copied().unwrap_or_default();
    let color_slot = GPU_TEXT_BRUSH_EFFECT_FIRST_STOP_SLOT * 4;
    assert_eq!(uniform(0), GPU_TEXT_BRUSH_KIND_SOLID);
    assert!((uniform(color_slot) - Color::BLUE.r()).abs() < f32::EPSILON);
    assert!((uniform(color_slot + 1) - Color::BLUE.g()).abs() < f32::EPSILON);
    assert!((uniform(color_slot + 2) - Color::BLUE.b()).abs() < f32::EPSILON);
    assert!((uniform(color_slot + 3) - Color::BLUE.a()).abs() < f32::EPSILON);
    assert!((uniform(3) - 0.25).abs() < f32::EPSILON);
}

#[test]
fn push_text_style_draws_wrap_newline_gap_color_spans_use_direct_path() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle::default();
    let text = AnnotatedString::builder()
        .push_style(cranpose_ui::text::SpanStyle {
            color: Some(Color::RED),
            ..Default::default()
        })
        .append("ABC")
        .pop()
        .append("\n")
        .push_style(cranpose_ui::text::SpanStyle {
            color: Some(Color::RED),
            ..Default::default()
        })
        .append("DEF")
        .pop()
        .to_annotated_string();
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 220.0,
        height: 56.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(26),
            &text,
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        scene.images().len(),
        0,
        "no software fallback should be used"
    );
    assert_eq!(scene.texts().len(), 1);
    assert_eq!(
        scene.effect_layers().len(),
        0,
        "solid color spans use software text raster colors, no GPU shader needed"
    );
    let red_ranges: Vec<_> = scene.texts()[0]
        .text
        .string()
        .span_styles()
        .iter()
        .filter(|span| span.item.color == Some(Color::RED))
        .map(|span| span.range.clone())
        .collect();
    assert_eq!(
        red_ranges.len(),
        2,
        "span colors should be preserved for both wrapped lines"
    );
}

#[test]
fn push_text_style_draws_mixed_bidi_wrapped_color_spans_use_direct_path() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let style = TextStyle::default();
    let source_text = AnnotatedString::builder()
        .push_style(cranpose_ui::text::SpanStyle {
            color: Some(Color::RED),
            ..Default::default()
        })
        .append("abc אבג def דהו ghi jkl mno")
        .pop()
        .to_annotated_string();
    let options = TextLayoutOptions {
        overflow: TextOverflow::Clip,
        soft_wrap: true,
        max_lines: usize::MAX,
        min_lines: 1,
    };
    let prepared = prepare_text_layout_for_test(&source_text, &style, options, Some(64.0));
    assert!(
        prepared.layout.line_count() > 1,
        "test setup should produce wrapped multiline text: {:?}",
        prepared.text
    );
    let rect = Rect {
        x: 8.0,
        y: 20.0,
        width: 240.0,
        height: 96.0,
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &TextPrimitiveNode {
            layout: prepared.layout.clone(),
            ..text_node(
                NodeId(27),
                &AnnotatedString::from(Arc::clone(&prepared.text)),
                &style,
                14.0,
                options,
            )
        },
        placement(rect, rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(
        scene.images().len(),
        0,
        "no software fallback should be used"
    );
    assert_eq!(scene.texts().len(), 1);
    assert_eq!(
        scene.effect_layers().len(),
        0,
        "solid color spans use software text raster colors, no GPU shader needed"
    );
    assert!(
        scene.texts()[0]
            .text
            .string()
            .span_styles()
            .iter()
            .any(|span| span.item.color == Some(Color::RED)),
        "span color should be preserved for software text raster rendering"
    );
}

#[test]
fn push_text_style_draws_keeps_static_and_animated_text_geometry_in_scene_space() {
    let base_rect = Rect {
        x: 8.25,
        y: 10.75,
        width: 180.0,
        height: 28.0,
    };
    let static_style = TextStyle::from_paragraph_style(cranpose_ui::ParagraphStyle {
        text_motion: Some(TextMotion::Static),
        ..Default::default()
    });
    let animated_style = TextStyle::from_paragraph_style(cranpose_ui::ParagraphStyle {
        text_motion: Some(TextMotion::Animated),
        ..Default::default()
    });

    let mut static_scenes = FrameScenes::default();

    let mut static_scene = static_scenes.open_root();
    push_text_style_draws_for_test(
        static_scene.bank(),
        &text_node(
            NodeId(9),
            &AnnotatedString::from("Motion"),
            &static_style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(base_rect, base_rect, &GraphicsLayer::default(), None),
    );

    let mut animated_scenes = FrameScenes::default();

    let mut animated_scene = animated_scenes.open_root();
    push_text_style_draws_for_test(
        animated_scene.bank(),
        &text_node(
            NodeId(10),
            &AnnotatedString::from("Motion"),
            &animated_style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(base_rect, base_rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(static_scene.texts().len(), 1);
    assert_eq!(animated_scene.texts().len(), 1);
    assert!((static_scene.texts()[0].rect.x - base_rect.x).abs() < f32::EPSILON);
    assert!((static_scene.texts()[0].rect.y - base_rect.y).abs() < f32::EPSILON);
    assert!((animated_scene.texts()[0].rect.x - base_rect.x).abs() < f32::EPSILON);
    assert!((animated_scene.texts()[0].rect.y - base_rect.y).abs() < f32::EPSILON);
}

#[test]
fn push_text_style_draws_stroke_keeps_mask_and_effect_bounds_in_scene_space() {
    let base_rect = Rect {
        x: 8.25,
        y: 10.75,
        width: 180.0,
        height: 28.0,
    };
    let static_style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            draw_style: Some(TextDrawStyle::Stroke { width: 4.0 }),
            ..Default::default()
        },
        paragraph_style: cranpose_ui::ParagraphStyle {
            text_motion: Some(TextMotion::Static),
            ..Default::default()
        },
    };
    let animated_style = TextStyle {
        span_style: static_style.span_style.clone(),
        paragraph_style: cranpose_ui::ParagraphStyle {
            text_motion: Some(TextMotion::Animated),
            ..Default::default()
        },
    };

    let mut static_scenes = FrameScenes::default();

    let mut static_scene = static_scenes.open_root();
    push_text_style_draws_for_test(
        static_scene.bank(),
        &text_node(
            NodeId(22),
            &AnnotatedString::from("Stroke Motion"),
            &static_style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(base_rect, base_rect, &GraphicsLayer::default(), None),
    );

    let mut animated_scenes = FrameScenes::default();

    let mut animated_scene = animated_scenes.open_root();
    push_text_style_draws_for_test(
        animated_scene.bank(),
        &text_node(
            NodeId(23),
            &AnnotatedString::from("Stroke Motion"),
            &animated_style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(base_rect, base_rect, &GraphicsLayer::default(), None),
    );

    assert_eq!(static_scene.texts().len(), 1);
    assert_eq!(static_scene.effect_layers().len(), 1);
    assert_eq!(animated_scene.texts().len(), 1);
    assert_eq!(animated_scene.effect_layers().len(), 1);

    let expected_padding = stroke_effect_padding_local(4.0);
    assert!((static_scene.texts()[0].rect.x - base_rect.x).abs() < f32::EPSILON);
    assert!((static_scene.texts()[0].rect.y - base_rect.y).abs() < f32::EPSILON);
    let static_mask_rect = static_scene.texts()[0].rect;
    assert!(
        (static_scene.effect_layers()[0].rect.x - (static_mask_rect.x - expected_padding)).abs()
            < f32::EPSILON
            && (static_scene.effect_layers()[0].rect.y - (static_mask_rect.y - expected_padding))
                .abs()
                < f32::EPSILON
    );

    assert!((animated_scene.texts()[0].rect.x - base_rect.x).abs() < f32::EPSILON);
    assert!((animated_scene.texts()[0].rect.y - base_rect.y).abs() < f32::EPSILON);
    let animated_mask_rect = animated_scene.texts()[0].rect;
    assert!(
        (animated_scene.effect_layers()[0].rect.x - (animated_mask_rect.x - expected_padding))
            .abs()
            < f32::EPSILON
            && (animated_scene.effect_layers()[0].rect.y
                - (animated_mask_rect.y - expected_padding))
                .abs()
                < f32::EPSILON
    );
}

#[test]
fn push_text_style_draws_gradient_keeps_mask_and_effect_bounds_in_scene_space() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let base_rect = Rect {
        x: 8.25,
        y: 10.75,
        width: 180.2,
        height: 28.4,
    };
    let style = TextStyle {
        span_style: cranpose_ui::SpanStyle {
            brush: Some(Brush::linear_gradient_range(
                vec![Color(0.2, 0.9, 1.0, 1.0), Color(1.0, 0.7, 0.5, 1.0)],
                Point::new(0.0, 0.0),
                Point::new(180.0, 0.0),
            )),
            ..Default::default()
        },
        paragraph_style: cranpose_ui::ParagraphStyle {
            text_motion: Some(TextMotion::Static),
            ..Default::default()
        },
    };

    push_text_style_draws_for_test(
        scene.bank(),
        &text_node(
            NodeId(11),
            &AnnotatedString::from("Gradient static"),
            &style,
            14.0,
            TextLayoutOptions::default(),
        ),
        placement(base_rect, base_rect, &GraphicsLayer::default(), None),
    );

    assert!(
        scene.images().is_empty(),
        "gradient text should not use rasterized image fallback"
    );
    assert_eq!(
        scene.texts().len(),
        1,
        "gradient should emit a raster mask text draw"
    );
    assert_eq!(
        scene.effect_layers().len(),
        1,
        "gradient should emit one runtime shader effect layer"
    );

    let text_draw = &scene.texts()[0];
    assert!((text_draw.rect.x - base_rect.x).abs() < f32::EPSILON);
    assert!((text_draw.rect.y - base_rect.y).abs() < f32::EPSILON);

    let effect_layer = &scene.effect_layers()[0];
    assert!((effect_layer.rect.x - base_rect.x).abs() < f32::EPSILON);
    assert!((effect_layer.rect.y - base_rect.y).abs() < f32::EPSILON);
    assert!((effect_layer.rect.width - base_rect.width).abs() < 1e-3);
    assert!((effect_layer.rect.height - base_rect.height).abs() < 1e-3);
    let Some(RenderEffect::Shader { .. }) = effect_layer.effect.as_ref() else {
        panic!("gradient text should use runtime shader effect");
    };
}

fn text_draw_primitive(rect: Rect, text: &str) -> DrawPrimitive {
    DrawPrimitive::Text(Box::new(cranpose_ui_graphics::TextPrimitive {
        rect,
        text: Rc::from(text),
        style: cranpose_ui_graphics::DrawTextStyle::new(16.0),
        brush: Brush::solid(Color::WHITE),
        layout: crate::test_support::draw_text_layout(
            text,
            &cranpose_ui_graphics::DrawTextStyle::new(16.0),
        ),
    }))
}

#[test]
fn a_text_draw_primitive_joins_the_scene_text_list_the_text_nodes_use() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    push_draw_primitive(
        &text_draw_primitive(
            Rect {
                x: 4.0,
                y: 5.0,
                width: 60.0,
                height: 20.0,
            },
            "SCORE",
        ),
        &ContentContext {
            layer_bounds: Rect {
                x: 10.0,
                y: 20.0,
                width: 200.0,
                height: 100.0,
            },
            local_layer: &GraphicsLayer::default(),
            visual_clip: None,
            rounding: None,
            anchor: None,
            motion_context_animated: false,
        },
        scene.bank(),
        None,
        None,
    );

    assert_eq!(
        scene.texts().len(),
        1,
        "text must reach the glyph-atlas path"
    );
    assert!(
        shape_records(&mut scene).is_empty() && scene.images().is_empty(),
        "text must not be lowered into a shape or a rasterized image"
    );
    let text = &scene.texts()[0];
    assert_eq!(text.text.string().text(), "SCORE");
    assert_eq!(text.rect.x, 14.0);
    assert_eq!(text.rect.y, 25.0);
    assert_eq!(text.color, Color::WHITE);
    assert!(
        scene
            .draw_ops()
            .iter()
            .any(|op| matches!(op.kind, crate::scene::DrawOpKind::Text(_))),
        "the run must be ordered with the rest of the layer's draws"
    );
}

#[test]
fn text_draw_primitives_keep_their_z_order_against_the_shapes_around_them() {
    let mut scenes = FrameScenes::default();
    let mut scene = scenes.open_root();
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    };
    let backdrop = DrawPrimitive::Rect {
        rect: bounds,
        brush: Brush::solid(Color::BLACK),
        stroke: None,
    };
    for primitive in [
        backdrop,
        text_draw_primitive(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 20.0,
            },
            "HUD",
        ),
    ] {
        push_draw_primitive(
            &primitive,
            &ContentContext {
                layer_bounds: bounds,
                local_layer: &GraphicsLayer::default(),
                visual_clip: None,
                rounding: None,
                anchor: None,
                motion_context_animated: false,
            },
            scene.bank(),
            None,
            None,
        );
    }

    assert_eq!(shape_records(&mut scene).len(), 1);
    assert_eq!(scene.texts().len(), 1);
    let layer = scene.close();
    let scene = scenes.view(layer);
    let z_of = |kind: fn(&crate::scene::DrawOpKind) -> bool| {
        scene
            .draw_ops()
            .iter()
            .find(|op| kind(&op.kind))
            .map(|op| op.z_index)
            .expect("op present")
    };
    assert!(
        z_of(|kind| matches!(kind, crate::scene::DrawOpKind::Text(_)))
            > z_of(|kind| matches!(kind, crate::scene::DrawOpKind::Run(_))),
        "text drawn after a rect must composite above it"
    );
}
