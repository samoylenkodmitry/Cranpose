use cranpose_render_common::{
    graph::{DrawRunNode, LayerNode, PrimitiveEntry, PrimitiveNode, PrimitivePhase, RenderNode},
    scene_store::SceneStore,
};
use cranpose_ui_graphics::{
    CompositingStrategy, DrawPrimitive, LayerShape, RenderEffect, RoundedCornerShape, Size,
};

use super::{
    layer_motion::{ANIMATED_RASTER_STEPS_PER_OCTAVE, animated_raster_scale},
    rounded_clip_corners::RoundedClipCorners,
    *,
};
use crate::scenes::{FrameScenes, LayerIndex, SceneView};

// The scenes a frame collects of a root, and the root's layer among them.
struct Collected {
    scenes: FrameScenes,
    root: LayerIndex,
}

impl Collected {
    fn root(&self) -> SceneView<'_> {
        self.scenes.view(self.root)
    }

    // The root's last child.
    fn child(&self) -> &ChildLayer {
        self.root()
            .children()
            .last()
            .expect("a turned layer isolates")
    }
}

// Collects `root` written into a store of its own, as a frame collects its
// scene's root.
fn collect_layer(root: &LayerNode, motion: &mut LayerMotion, root_scale: f32) -> Collected {
    let store = SceneStore::from_layer(root);
    let layer = store.root_layer().expect("the store holds the layer");
    let mut scenes = FrameScenes::default();
    let root = collect_root(
        layer,
        (store.update(), None),
        (None, None),
        motion,
        root_scale,
        &mut scenes,
    );
    Collected { scenes, root }
}

fn placement_of(layer: &LayerNode, raster_scale: RasterScale) -> Placement {
    let store = SceneStore::from_layer(layer);
    child_placement(
        &Visit::of(store.root_layer().expect("the store holds the layer")),
        raster_scale,
    )
}

const fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn raster_scale(
    motion: &mut LayerMotion,
    node_id: Option<NodeId>,
    scale: f32,
    content_hash: u64,
    cacheable: bool,
) -> f32 {
    let store = SceneStore::from_layer(&LayerNode {
        node_id,
        ..Default::default()
    });
    let layer = store.root_layer().expect("the store holds the layer");
    let policy = if cacheable {
        CachePolicy::Auto
    } else {
        CachePolicy::None
    };
    let content = (content_hash, SceneUpdate::default());
    let held = motion.held_raster(layer, (scale, policy), content);
    motion.record(layer, (scale, held.drawn(false)), content_hash);
    held.surface
}

fn corners(width: f32, height: f32, radius: f32) -> RoundedClipCorners {
    RoundedClipCorners::of(
        LayerRoundedClip {
            rect: rect(0.0, 0.0, width, height),
            radii: [radius; 4],
        },
        RasterScale::Exact(1.0),
    )
}

fn drawn_node(primitive: DrawPrimitive) -> RenderNode {
    RenderNode::Primitive(PrimitiveEntry {
        phase: PrimitivePhase::BeforeChildren,
        node: PrimitiveNode::Draw(Box::new(cranpose_render_common::graph::DrawPrimitiveNode {
            primitive,
            clip: None,
        })),
    })
}

fn snap_test_text() -> DrawPrimitive {
    DrawPrimitive::Text(Box::new(cranpose_ui_graphics::TextPrimitive {
        rect: rect(0.0, 0.0, 60.0, 20.0),
        text: std::rc::Rc::from("pixel"),
        style: cranpose_ui_graphics::DrawTextStyle::new(16.0),
        brush: cranpose_ui_graphics::Brush::solid(cranpose_ui_graphics::Color::WHITE),
        layout: crate::test_support::draw_text_layout(
            "pixel",
            &cranpose_ui_graphics::DrawTextStyle::new(16.0),
        ),
    }))
}

fn snap_test_rect() -> DrawPrimitive {
    DrawPrimitive::Rect {
        rect: rect(0.0, 0.0, 60.0, 20.0),
        brush: cranpose_ui_graphics::Brush::solid(cranpose_ui_graphics::Color::WHITE),
        stroke: None,
    }
}

fn phase_draw(x: f32, phase: PrimitivePhase, recorded: bool) -> RenderNode {
    let primitive = solid(rect(x, 0.0, 1.0, 1.0));
    if recorded {
        RenderNode::DrawRun(DrawRunNode::new(phase, vec![primitive]))
    } else {
        RenderNode::Primitive(PrimitiveEntry {
            phase,
            node: PrimitiveNode::Draw(Box::new(cranpose_render_common::graph::DrawPrimitiveNode {
                primitive,
                clip: None,
            })),
        })
    }
}

fn walk_light() -> WalkLight<'static> {
    WalkLight::Window(ShadowLight::for_window(100.0, 100.0, 1.0, 1.0))
}

fn walk_settings<'a>(light: &'a WalkLight<'a>) -> WalkSettings<'a> {
    WalkSettings {
        raster_scale: RasterScale::Exact(1.0),
        light,
        wants_pixel_sensitive: false,
        update: SceneUpdate::default(),
        in_space: false,
        shown: None,
        paint: &GraphicsLayer::DEFAULT,
        retained: None,
    }
}

#[test]
fn deferred_draws_keep_their_order_after_interleaved_children() {
    let before = PrimitivePhase::BeforeChildren;
    let after = PrimitivePhase::AfterChildren;
    let layer = |children| LayerNode {
        size: Size::new(20.0, 20.0),
        children,
        ..Default::default()
    };
    let cases = [
        (Vec::new(), Vec::new()),
        (vec![phase_draw(1.0, before, true)], vec![1.0]),
        (vec![phase_draw(1.0, after, false)], vec![1.0]),
        (
            vec![
                phase_draw(1.0, before, true),
                phase_draw(2.0, after, false),
                RenderNode::Layer(Box::new(layer(vec![phase_draw(3.0, before, true)]))),
                phase_draw(4.0, after, true),
                phase_draw(5.0, before, true),
                phase_draw(6.0, after, false),
            ],
            vec![1.0, 3.0, 5.0, 2.0, 4.0, 6.0],
        ),
        (
            vec![
                phase_draw(1.0, after, true),
                RenderNode::Layer(Box::new(layer(vec![phase_draw(2.0, after, true)]))),
                phase_draw(3.0, before, true),
            ],
            vec![2.0, 3.0, 1.0],
        ),
    ];
    for (children, expected) in cases {
        let collected = collect_layer(&layer(children), &mut LayerMotion::default(), 1.0);
        let positions: Vec<_> = collected
            .root()
            .runs()
            .iter()
            .map(|run| run.bounds.x)
            .collect();
        assert_eq!(positions, expected);
    }
}

#[test]
fn rigid_snap_distinguishes_own_draws_from_descendant_text() {
    let cases = [
        (Vec::new(), false, false),
        (vec![drawn_node(DrawPrimitive::Content)], false, false),
        (vec![drawn_node(snap_test_rect())], false, true),
        (vec![drawn_node(snap_test_text())], true, true),
        (
            vec![drawn_node(DrawPrimitive::Blend {
                primitive: Box::new(snap_test_text()),
                blend_mode: BlendMode::Multiply,
            })],
            true,
            true,
        ),
        (
            vec![RenderNode::DrawRun(DrawRunNode::new(
                PrimitivePhase::BeforeChildren,
                vec![snap_test_rect(), snap_test_text()],
            ))],
            true,
            true,
        ),
        (
            vec![RenderNode::Layer(Box::new(LayerNode {
                children: vec![drawn_node(snap_test_text())],
                ..Default::default()
            }))],
            false,
            false,
        ),
        (
            vec![
                drawn_node(DrawPrimitive::Content),
                drawn_node(snap_test_text()),
                drawn_node(DrawPrimitive::Content),
            ],
            true,
            true,
        ),
    ];
    for (children, stationary, translated) in cases {
        let store = SceneStore::from_layer(&LayerNode {
            children,
            ..LayerNode::default()
        });
        let layer = store.root_layer().expect("the store holds the layer");
        assert_eq!(
            content_needs_rigid_snap(layer, ContentMotion::Still),
            stationary
        );
        assert_eq!(
            content_needs_rigid_snap(layer, ContentMotion::Translated),
            translated
        );
    }
}

#[test]
fn isolated_layers_snap_their_own_text_and_translating_text_descendants() {
    let context = cranpose_ui::AppContext::new();
    context.enter(|| {
        for (node, translated, expected) in [
            (drawn_node(snap_test_text()), false, true),
            (
                RenderNode::Layer(Box::new(LayerNode {
                    size: Size::new(60.0, 20.0),
                    transform_to_parent: ProjectiveTransform::translation(2.5, 3.5),
                    children: vec![drawn_node(snap_test_text())],
                    ..Default::default()
                })),
                false,
                true,
            ),
            (drawn_node(snap_test_rect()), false, false),
            (drawn_node(snap_test_rect()), true, true),
        ] {
            let layer = LayerNode {
                size: Size::new(100.0, 60.0),
                children: vec![node],
                ..Default::default()
            };
            let store = SceneStore::from_layer(&layer);
            let light = walk_light();
            let mut scenes = FrameScenes::default();
            let mut parent = scenes.open_root();
            collect_isolated_child(
                &Visit::of(store.root_layer().expect("the store holds the layer")),
                &mut LayerMotion::default(),
                &WalkContext {
                    offset: Point::new(0.3, 0.7),
                    visual_clip: None,
                    rounding: None,
                    snap_anchor: None,
                    translated,
                    settings: &walk_settings(&light),
                    cull: None,
                },
                MeshChildren::new(),
                &mut parent,
            );
            let child = parent.children().last().expect("the child is pushed");
            assert_eq!(child.snap_anchor.is_some(), expected);
        }
    });
}

#[test]
fn content_clear_of_every_corner_square_is_admitted() {
    assert!(corners(200.0, 100.0, 20.0).admits(rect(20.0, 20.0, 160.0, 60.0)));
}

#[test]
fn content_inside_the_corner_circle_is_admitted() {
    assert!(corners(200.0, 100.0, 20.0).admits(rect(14.0, 14.0, 60.0, 60.0)));
}

#[test]
fn content_reaching_the_corner_cut_is_refused() {
    assert!(!corners(200.0, 100.0, 20.0).admits(rect(2.0, 2.0, 60.0, 60.0)));
}

#[test]
fn content_touching_the_edge_between_corners_is_admitted() {
    assert!(corners(200.0, 100.0, 20.0).admits(rect(40.0, 0.0, 100.0, 100.0)));
}

fn rounded_layer(radius: f32, content: RenderNode) -> LayerNode {
    LayerNode {
        size: Size::new(200.0, 100.0),
        graphics_layer: GraphicsLayer {
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(radius)),
            ..Default::default()
        }
        .into(),
        children: vec![content],
        ..Default::default()
    }
}

fn white_rect(bounds: Rect) -> DrawPrimitive {
    DrawPrimitive::Rect {
        rect: bounds,
        brush: cranpose_ui_graphics::Brush::solid(cranpose_ui_graphics::Color::WHITE),
        stroke: None,
    }
}

fn shapes_run(primitives: Vec<DrawPrimitive>) -> RenderNode {
    RenderNode::DrawRun(DrawRunNode::new(PrimitivePhase::BeforeChildren, primitives))
}

#[test]
fn a_rounded_layer_whose_shapes_enter_a_corner_draws_in_place_rounded() {
    let full = rounded_layer(
        20.0,
        shapes_run(vec![white_rect(rect(0.0, 0.0, 200.0, 100.0))]),
    );
    assert!(matches!(
        placement_of(&full, RasterScale::Exact(1.0)),
        Placement::DirectRounded(_, radius) if radius == 20.0
    ));
    let loose = rounded_layer(20.0, drawn_node(white_rect(rect(0.0, 0.0, 120.0, 100.0))));
    assert!(matches!(
        placement_of(&loose, RasterScale::Exact(1.0)),
        Placement::DirectRounded(..)
    ));
    let inside = rounded_layer(
        20.0,
        shapes_run(vec![white_rect(rect(14.0, 14.0, 172.0, 72.0))]),
    );
    assert!(
        matches!(
            placement_of(&inside, RasterScale::Exact(1.0)),
            Placement::Direct(_)
        ),
        "content clear of the corners needs no rounding at all"
    );
}

/// A 2 by 2 image drawn over `bounds`.
fn image_over(bounds: Rect) -> DrawPrimitive {
    DrawPrimitive::Image {
        rect: bounds,
        image: cranpose_ui_graphics::ImageBitmap::from_rgba8(2, 2, vec![255; 16])
            .expect("a 2 by 2 image"),
        alpha: 1.0,
        color_filter: None,
        sampling: cranpose_ui_graphics::ImageSampling::Linear,
        src_rect: None,
    }
}

#[test]
fn a_rounded_layer_whose_image_enters_a_corner_draws_in_place_rounded() {
    let loose = rounded_layer(20.0, drawn_node(image_over(rect(0.0, 0.0, 200.0, 100.0))));
    assert!(matches!(
        placement_of(&loose, RasterScale::Exact(1.0)),
        Placement::DirectRounded(_, radius) if radius == 20.0
    ));
    let in_a_run = rounded_layer(
        20.0,
        shapes_run(vec![
            white_rect(rect(0.0, 0.0, 200.0, 100.0)),
            image_over(rect(0.0, 0.0, 60.0, 60.0)),
        ]),
    );
    assert!(matches!(
        placement_of(&in_a_run, RasterScale::Exact(1.0)),
        Placement::DirectRounded(..)
    ));
}

#[test]
fn a_rounded_layer_whose_text_enters_a_corner_isolates() {
    let text = rounded_layer(20.0, drawn_node(snap_test_text()));
    assert!(matches!(
        placement_of(&text, RasterScale::Exact(1.0)),
        Placement::Isolated
    ));
    let mut mixed = rounded_layer(
        20.0,
        shapes_run(vec![white_rect(rect(0.0, 0.0, 200.0, 100.0))]),
    );
    mixed.children.push(drawn_node(snap_test_text()));
    assert!(matches!(
        placement_of(&mixed, RasterScale::Exact(1.0)),
        Placement::Isolated
    ));
}

fn child_at(x: f32, y: f32, width: f32, height: f32, content: RenderNode) -> RenderNode {
    RenderNode::Layer(Box::new(LayerNode {
        size: Size::new(width, height),
        transform_to_parent: ProjectiveTransform::translation(x, y),
        children: vec![content],
        ..Default::default()
    }))
}

fn text_in_a_child_at(x: f32, y: f32) -> LayerNode {
    let text = child_at(x, y, 60.0, 20.0, shapes_run(vec![snap_test_text()]));
    let mut layer = rounded_layer(
        20.0,
        shapes_run(vec![white_rect(rect(0.0, 0.0, 200.0, 100.0))]),
    );
    layer.children.push(child_at(0.0, 0.0, 200.0, 100.0, text));
    layer
}

#[test]
fn a_rounded_layer_finds_text_its_child_layers_put_in_a_corner() {
    assert!(matches!(
        placement_of(&text_in_a_child_at(0.0, 0.0), RasterScale::Exact(1.0)),
        Placement::Isolated
    ));
    assert!(matches!(
        placement_of(&text_in_a_child_at(60.0, 40.0), RasterScale::Exact(1.0)),
        Placement::DirectRounded(..)
    ));
}

#[test]
fn a_rounded_layer_with_uneven_corners_isolates_shapes_in_a_corner() {
    let mut layer = rounded_layer(
        20.0,
        shapes_run(vec![white_rect(rect(0.0, 0.0, 200.0, 100.0))]),
    );
    layer.graphics_layer.shape = LayerShape::Rounded(RoundedCornerShape::new(20.0, 20.0, 4.0, 4.0));
    assert!(matches!(
        placement_of(&layer, RasterScale::Exact(1.0)),
        Placement::Isolated
    ));
}

#[test]
fn a_rounded_layer_its_parent_clip_holds_draws_in_place_whatever_the_float_sums() {
    // From the workspace port on a phone: the bar lies inside the panel's
    // clip, but the panel clip met with the bar's rect sums its width an
    // ulp away from the bar's own.
    let bar = LayerNode {
        size: Size::new(218.33333, 4.0),
        graphics_layer: GraphicsLayer {
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(2.0)),
            ..Default::default()
        }
        .into(),
        transform_to_parent: ProjectiveTransform::translation(979.3333, 220.33334),
        children: vec![shapes_run(vec![white_rect(rect(0.0, 0.0, 218.33333, 4.0))])],
        ..Default::default()
    };
    let light = walk_light();
    let panel = WalkContext {
        offset: Point::default(),
        visual_clip: Some(rect(900.0, 204.33334, 380.0, 147.66666)),
        rounding: None,
        snap_anchor: None,
        translated: false,
        settings: &walk_settings(&light),
        cull: None,
    };
    assert!(matches!(
        placement_of(&bar, panel.settings.raster_scale),
        Placement::DirectRounded(..)
    ));
    let rounding = Some(ClipRounding {
        rect: rect(979.3333, 220.33334, 218.33333, 4.0),
        radius: 2.0,
    });
    let rounded = WalkContext {
        visual_clip: Some(rect(979.3333, 220.33334, 218.33333, 4.0)),
        rounding,
        ..panel
    };
    assert_eq!(
        rounding_within(Some(rect(979.3333, 220.33334, 218.33333, 4.0)), &rounded),
        rounding
    );
    assert_eq!(
        rounding_within(None, &rounded),
        rounding,
        "a layer with no clip keeps the rounding"
    );
    assert_eq!(
        rounding_within(Some(rect(979.3333, 220.33334, 100.0, 4.0)), &rounded),
        None,
        "a clip that cuts the rounded one keeps none"
    );
}

#[test]
fn shapes_of_a_rounded_layer_drawn_in_place_take_its_radius_and_nothing_else_does() {
    let mut parent = LayerNode {
        size: Size::new(400.0, 300.0),
        ..Default::default()
    };
    parent
        .children
        .push(RenderNode::Layer(Box::new(rounded_layer(
            20.0,
            shapes_run(vec![white_rect(rect(0.0, 0.0, 200.0, 100.0))]),
        ))));
    parent
        .children
        .push(shapes_run(vec![white_rect(rect(0.0, 200.0, 50.0, 50.0))]));
    let scene = collect_layer(&parent, &mut LayerMotion::default(), 1.0);
    let scene = scene.root();
    assert!(
        scene.children().is_empty(),
        "the rounded layer composites nothing"
    );
    let radii: Vec<Option<f32>> = scene
        .runs()
        .iter()
        .map(|run| run.placement.rounding().map(|rounding| rounding.radius))
        .collect();
    assert_eq!(radii, vec![Some(20.0), None]);
    assert_eq!(
        scene.runs()[0].placement.clip(),
        Some(rect(0.0, 0.0, 200.0, 100.0))
    );
}

#[test]
fn an_animated_raster_scale_is_never_smaller_and_at_most_one_step_larger() {
    let step = 2f32.powf(1.0 / ANIMATED_RASTER_STEPS_PER_OCTAVE);
    for index in 0..400 {
        let scale = 0.25 + index as f32 * 0.01;
        let raster = animated_raster_scale(scale);
        assert!(raster >= scale, "{scale} rasterized at {raster}");
        assert!(
            raster <= scale * step * 1.0001,
            "{scale} rasterized at {raster}, more than one step up"
        );
    }
    assert_eq!(animated_raster_scale(0.9), animated_raster_scale(0.905));
    assert_eq!(animated_raster_scale(1.0), 1.0);
}

#[test]
fn layer_motion_keeps_the_raster_for_unchanged_content_across_small_scale_changes() {
    let mut motion = LayerMotion::default();
    assert_eq!(
        raster_scale(&mut motion, Some(NodeId(1)), 0.9, 7, true),
        0.9,
        "a layer seen for the first time rasterizes at its own scale"
    );
    motion.end_frame();
    assert_eq!(
        raster_scale(&mut motion, Some(NodeId(1)), 0.91, 7, true),
        0.9
    );
    motion.end_frame();
    assert_eq!(
        raster_scale(&mut motion, Some(NodeId(1)), 0.91, 7, true),
        0.9,
        "a repeated scale must not reposition the content on a different raster grid"
    );
    motion.end_frame();
    assert_eq!(
        raster_scale(&mut motion, Some(NodeId(1)), 0.92, 8, true),
        0.9,
        "content that changes while the scale moves stays on the raster it had"
    );
    motion.end_frame();
    assert_eq!(
        raster_scale(&mut motion, Some(NodeId(1)), 0.92, 9, true),
        0.92,
        "new content at rest is drawn afresh anyway, so it rasterizes at its own scale"
    );
    motion.end_frame();
    assert_eq!(
        raster_scale(&mut motion, Some(NodeId(1)), 0.93, 8, false),
        0.93,
        "a layer the cache cannot hold gains nothing from a stepped scale"
    );
    assert_eq!(raster_scale(&mut motion, None, 0.93, 8, true), 0.93);
    motion.end_frame();
    motion.end_frame();
    assert_eq!(
        raster_scale(&mut motion, Some(NodeId(1)), 0.95, 8, true),
        0.95,
        "a layer missing from the last frame starts over"
    );
}

#[test]
fn a_scaling_layer_keeps_its_raster_within_the_resolution_range() {
    let mut motion = LayerMotion::default();
    let mut frame = |scale: f32| {
        let raster = raster_scale(&mut motion, Some(NodeId(1)), scale, 7, true);
        motion.end_frame();
        raster
    };
    assert_eq!(frame(1.0), 1.0);
    for scale in [0.95, 0.8, 0.6, 0.51, 0.7, 0.99, 1.04, 1.08, 1.08] {
        assert_eq!(frame(scale), 1.0, "{scale} draws from the raster at 1.0");
    }
    let shrunk = frame(0.45);
    assert_eq!(
        shrunk,
        animated_raster_scale(0.45),
        "past an octave down the raster steps down"
    );
    assert_eq!(frame(0.3), shrunk);
    let grown = frame(0.55);
    assert_eq!(
        grown,
        animated_raster_scale(0.55),
        "a scale the raster no longer covers steps up"
    );
    assert!(grown > shrunk);
}

fn turn(degrees: f32) -> ProjectiveTransform {
    let (sin, cos) = degrees.to_radians().sin_cos();
    ProjectiveTransform::from_rect_to_quad(
        rect(0.0, 0.0, 1.0, 1.0),
        [[0.0, 0.0], [cos, sin], [-sin, cos], [cos - sin, sin + cos]],
    )
}

fn solid(primitive_rect: Rect) -> DrawPrimitive {
    DrawPrimitive::Rect {
        rect: primitive_rect,
        brush: cranpose_ui_graphics::Brush::solid(cranpose_ui_graphics::Color::WHITE),
        stroke: None,
    }
}

fn run(primitives: Vec<DrawPrimitive>) -> RenderNode {
    RenderNode::DrawRun(DrawRunNode::new(PrimitivePhase::BeforeChildren, primitives))
}

fn turned_layer(
    transform: ProjectiveTransform,
    graphics_layer: GraphicsLayer,
    children: Vec<RenderNode>,
) -> LayerNode {
    LayerNode {
        size: Size::new(60.0, 40.0),
        transform_to_parent: transform,
        graphics_layer: graphics_layer.into(),
        children,
        ..Default::default()
    }
}

// What `layer` collects into under an unturned root: its isolated child
// last.
fn collected(layer: LayerNode) -> Collected {
    let root = LayerNode {
        size: Size::new(200.0, 200.0),
        children: vec![RenderNode::Layer(Box::new(layer))],
        ..Default::default()
    };
    collect_layer(&root, &mut LayerMotion::default(), 1.0)
}

#[test]
fn a_transform_that_scales_evenly_turns_and_moves_has_its_scale() {
    let scale_of = |transform| similarity_scale(transform).map(|scale| (scale * 1e4).round() / 1e4);
    assert_eq!(scale_of(turn(33.0)), Some(1.0));
    assert_eq!(
        scale_of(turn(-7.5).then(ProjectiveTransform::translation(12.0, -3.0))),
        Some(1.0)
    );
    assert_eq!(scale_of(ProjectiveTransform::uniform_scale(1.5)), Some(1.5));
    assert_eq!(
        scale_of(turn(20.0).then(ProjectiveTransform::uniform_scale(0.5))),
        Some(0.5)
    );
    assert_eq!(scale_of(ProjectiveTransform::uniform_scale(0.0)), None);
    assert_eq!(
        scale_of(ProjectiveTransform::from_rect_to_quad(
            rect(0.0, 0.0, 1.0, 1.0),
            [[0.0, 0.0], [2.0, 0.0], [0.0, 1.0], [2.0, 1.0]],
        )),
        None,
        "an uneven scale resamples"
    );
    assert_eq!(
        scale_of(ProjectiveTransform::from_rect_to_quad(
            rect(0.0, 0.0, 1.0, 1.0),
            [[0.0, 0.0], [1.0, 0.1], [0.0, 1.0], [0.8, 1.3]],
        )),
        None
    );
}

#[test]
fn a_scaled_layer_draws_in_place_at_its_raster_scale_until_its_scale_moves_within_a_held_raster() {
    assert_eq!(in_place_content_scale(1.0, 1.4), Some(1.0));
    assert_eq!(in_place_content_scale(0.7, 0.7), Some(0.7));
    assert_eq!(in_place_content_scale(0.7, 0.9), None);
}

#[test]
fn a_layer_that_scales_evenly_at_its_raster_scale_draws_in_place() {
    let scaled = |transform| {
        collected(turned_layer(
            transform,
            GraphicsLayer {
                scale: 0.7,
                ..Default::default()
            },
            vec![run(vec![solid(rect(0.0, 0.0, 60.0, 40.0))])],
        ))
    };
    assert!(
        scaled(ProjectiveTransform::uniform_scale(0.7))
            .child()
            .in_place
    );
    assert!(
        scaled(turn(20.0).then(ProjectiveTransform::uniform_scale(0.7)))
            .child()
            .in_place
    );
    assert!(
        !scaled(ProjectiveTransform::uniform_scale(0.5))
            .child()
            .in_place,
        "a transform scaling past the layer's raster scale composites its surface"
    );
}

#[test]
fn a_layer_that_only_turns_draws_in_place() {
    let child = collected(turned_layer(
        turn(20.0),
        GraphicsLayer::default(),
        vec![run(vec![
            solid(rect(0.0, 0.0, 60.0, 40.0)),
            solid(rect(4.0, 4.0, 8.0, 8.0)),
        ])],
    ));
    assert!(child.child().in_place);
}

#[test]
fn a_turned_layer_that_needs_a_surface_for_more_than_its_turn_keeps_it() {
    let content = || vec![run(vec![solid(rect(0.0, 0.0, 60.0, 40.0))])];
    for graphics_layer in [
        GraphicsLayer {
            alpha: 0.5,
            ..Default::default()
        },
        GraphicsLayer {
            compositing_strategy: CompositingStrategy::Offscreen,
            ..Default::default()
        },
        GraphicsLayer {
            blend_mode: BlendMode::Multiply,
            ..Default::default()
        },
        GraphicsLayer {
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::new(8.0, 8.0, 0.0, 0.0)),
            ..Default::default()
        },
    ] {
        let child = collected(turned_layer(turn(20.0), graphics_layer.clone(), content()));
        assert!(
            !child.child().in_place,
            "{graphics_layer:?} needs a surface"
        );
    }
    let scaled = collected(turned_layer(
        turn(20.0).then(ProjectiveTransform::uniform_scale(1.5)),
        GraphicsLayer::default(),
        content(),
    ));
    assert!(
        !scaled.child().in_place,
        "a scaled layer would resample what it draws"
    );
}

#[test]
fn content_that_blends_through_to_the_page_keeps_its_surface() {
    let child = collected(turned_layer(
        turn(20.0),
        GraphicsLayer::default(),
        vec![run(vec![
            solid(rect(0.0, 0.0, 60.0, 40.0)),
            DrawPrimitive::Blend {
                primitive: Box::new(solid(rect(10.0, 10.0, 20.0, 20.0))),
                blend_mode: BlendMode::DstOut,
            },
        ])],
    ));
    assert!(
        !child.child().in_place,
        "a hole punched in place would reach the pixels beneath the layer"
    );
}

#[test]
fn a_turned_layer_whose_clip_would_cut_a_turned_child_keeps_its_surface() {
    let inner = turned_layer(
        turn(30.0),
        GraphicsLayer::default(),
        vec![run(vec![solid(rect(0.0, 0.0, 60.0, 40.0))])],
    );
    let clipping = collected(turned_layer(
        turn(-10.0),
        GraphicsLayer {
            clip: true,
            ..Default::default()
        },
        vec![RenderNode::Layer(Box::new(inner.clone()))],
    ));
    let content = clipping.root().content(clipping.child());
    assert!(content.children()[0].in_place, "the inner layer only turns");
    assert!(
        !clipping.child().in_place,
        "a clip turned off the pixel grid is no scissor for the child it cuts"
    );
    let open = collected(turned_layer(
        turn(-10.0),
        GraphicsLayer::default(),
        vec![
            run(vec![solid(rect(0.0, 0.0, 60.0, 40.0))]),
            RenderNode::Layer(Box::new(inner)),
        ],
    ));
    assert!(open.child().in_place);
}

#[test]
fn a_turned_layer_with_an_image_keeps_its_surface() {
    let image = RenderNode::Primitive(PrimitiveEntry {
        phase: PrimitivePhase::BeforeChildren,
        node: PrimitiveNode::Draw(Box::new(cranpose_render_common::graph::DrawPrimitiveNode {
            primitive: DrawPrimitive::Image {
                rect: rect(0.0, 0.0, 60.0, 40.0),
                image: cranpose_ui_graphics::ImageBitmap::from_rgba8(1, 1, vec![255; 4])
                    .expect("a one-pixel bitmap"),
                alpha: 1.0,
                color_filter: None,
                sampling: cranpose_ui_graphics::ImageSampling::Nearest,
                src_rect: None,
            },
            clip: None,
        })),
    });
    let child = collected(turned_layer(
        turn(20.0),
        GraphicsLayer::default(),
        vec![image],
    ));
    assert!(
        !child.child().in_place,
        "an image drawn turned in place would have hard edges its filtered surface does not"
    );
}

fn glass_layer(transform: ProjectiveTransform) -> LayerNode {
    turned_layer(
        transform,
        GraphicsLayer {
            alpha: 0.5,
            backdrop_effect: Some(RenderEffect::blur(4.0)),
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
            ..Default::default()
        },
        Vec::new(),
    )
}

#[test]
fn a_detached_backdrop_keeps_its_original_capture_reach_and_paint_order() {
    let mut layer = glass_layer(ProjectiveTransform::translation(10.0, 20.0));
    layer.graphics_layer.alpha = 1.0;
    layer.graphics_layer.render_effect = Some(RenderEffect::blur(1.0));
    let root = LayerNode {
        size: Size::new(100.0, 100.0),
        clip_to_bounds: true,
        children: vec![RenderNode::Layer(Box::new(layer))],
        ..Default::default()
    };
    let collected = collect_layer(&root, &mut LayerMotion::default(), 1.0);
    let root = collected.root();
    let [backdrop] = root.backdrop_layers() else {
        panic!("the isolated layer's backdrop must be batched");
    };
    let [child] = root.children() else {
        panic!("one foreground surface");
    };
    assert!(root.backdrop(child).is_none());

    assert_eq!(
        backdrop.reach, None,
        "the attached path reads past the inherited clip"
    );
    assert_eq!(backdrop.clip, child.clip);
    assert!(
        backdrop.z_index < child.z_index,
        "glass reads the page before its foreground"
    );
}

/// The draw ops a root clipped to 100×100 collects around `child`.
fn draw_ops_under_clip(child: LayerNode) -> usize {
    let root = LayerNode {
        size: Size::new(100.0, 100.0),
        clip_to_bounds: true,
        children: vec![RenderNode::Layer(Box::new(child))],
        ..Default::default()
    };
    collect_layer(&root, &mut LayerMotion::default(), 1.0)
        .root()
        .draw_ops()
        .len()
}

const ROW: Rect = rect(0.0, 0.0, 100.0, 40.0);

// A row of bounds `ROW` at `y` that fills `fill`.
fn row_at(y: f32, fill: Rect, shadow_elevation: f32) -> LayerNode {
    LayerNode {
        size: ROW.size(),
        layer_bounds: Some(ROW),
        transform_to_parent: ProjectiveTransform::translation(0.0, y),
        graphics_layer: GraphicsLayer {
            shadow_elevation,
            ..Default::default()
        }
        .into(),
        children: vec![run(vec![solid(fill)])],
        ..Default::default()
    }
}

#[test]
fn a_contained_row_the_clip_leaves_out_is_not_collected() {
    assert!(
        draw_ops_under_clip(row_at(30.0, ROW, 0.0)) > 0,
        "a visible row draws"
    );
    assert_eq!(draw_ops_under_clip(row_at(300.0, ROW, 0.0)), 0);
}

#[test]
fn a_row_that_may_draw_past_its_bounds_is_collected_offscreen() {
    assert!(
        draw_ops_under_clip(row_at(300.0, rect(0.0, -250.0, 100.0, 290.0), 0.0)) > 0,
        "a fill past the row's bounds reaches the clip"
    );
    assert!(
        draw_ops_under_clip(row_at(101.5, ROW, 4.0)) > 0,
        "a shadow reaches past the row's bounds"
    );
}

fn text_root(style: cranpose_ui::TextStyle) -> (LayerNode, cranpose_ui::text::SharedTextStyle) {
    let style = cranpose_ui::text::SharedTextStyle::new(style);
    let text =
        crate::test_support::with_layout(cranpose_render_common::graph::TextPrimitiveNode::new(
            cranpose_render_common::graph::TextPrimitiveSpec {
                node_id: NodeId(5),
                rect: rect(0.0, 0.0, 80.0, 20.0),
                render_text: cranpose_ui::text::shared_plain_render_string("shared"),
                layout: Default::default(),
                text_style: style.clone(),
                font_size: 14.0,
                overflow: cranpose_ui::TextLayoutOptions::default().overflow,
                clip: None,
                paint: Default::default(),
            },
        ));
    let root = LayerNode {
        size: Size::new(100.0, 100.0),
        children: vec![RenderNode::Primitive(PrimitiveEntry {
            phase: PrimitivePhase::BeforeChildren,
            node: PrimitiveNode::Text(Box::new(text)),
        })],
        ..Default::default()
    };
    (root, style)
}

#[test]
fn a_plain_texts_draw_carries_its_nodes_style() {
    let (root, style) = text_root(cranpose_ui::TextStyle::default());
    let collected = collect_layer(&root, &mut LayerMotion::default(), 1.0);
    let scene = collected.root();
    assert_eq!(scene.texts().len(), 1, "text root collects one text draw");
    assert!(
        scene.texts()[0].text_style.ptr_eq(&style),
        "text draw retains node text style"
    );
}

#[test]
fn a_default_graphics_layer_child_still_clips_to_bounds_and_honors_alpha() {
    let clipped = LayerNode {
        size: Size::new(40.0, 20.0),
        clip_to_bounds: true,
        transform_to_parent: ProjectiveTransform::translation(10.0, 15.0),
        children: vec![
            run(vec![solid(rect(-20.0, -10.0, 100.0, 100.0))]),
            text_root(cranpose_ui::TextStyle::default()).0.children[0].clone(),
        ],
        ..Default::default()
    };
    let unclipped_sibling = LayerNode {
        size: Size::new(40.0, 20.0),
        transform_to_parent: ProjectiveTransform::translation(10.0, 15.0),
        children: vec![run(vec![solid(rect(0.0, 0.0, 10.0, 10.0))])],
        ..Default::default()
    };
    let painted_parent = LayerNode {
        size: Size::new(120.0, 120.0),
        graphics_layer: GraphicsLayer {
            alpha: 0.5,
            compositing_strategy: CompositingStrategy::ModulateAlpha,
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(8.0)),
            ..Default::default()
        }
        .into(),
        children: vec![
            RenderNode::Layer(Box::new(clipped)),
            RenderNode::Layer(Box::new(unclipped_sibling)),
        ],
        ..Default::default()
    };
    let root = LayerNode {
        size: Size::new(200.0, 200.0),
        children: vec![RenderNode::Layer(Box::new(painted_parent))],
        ..Default::default()
    };
    let collected = collect_layer(&root, &mut LayerMotion::default(), 1.0);
    let scene = collected.root();
    assert_eq!(scene.runs().len(), 2, "collects runs from both children");
    assert_eq!(
        scene.runs()[0].placement.clip(),
        Some(rect(10.0, 15.0, 40.0, 20.0)),
        "clip_to_bounds without GraphicsLayer cuts direct child draws to child bounds"
    );
    assert_eq!(
        scene.runs()[1].placement.clip(),
        Some(rect(0.0, 0.0, 120.0, 120.0)),
        "unclipped sibling keeps parent's clip"
    );
    assert!(
        scene.runs()[1].placement.rounding().is_some(),
        "sibling kept under parent's rounded clip keeps rounding"
    );
    assert_eq!(scene.texts().len(), 1, "clipped child text is collected");
    assert_eq!(
        scene.texts()[0].clip(),
        Some(rect(10.0, 15.0, 40.0, 20.0)),
        "clipped child text honors clip_to_bounds"
    );
    assert!(
        (scene.texts()[0].layer_paint().alpha() - 0.5).abs() < 1e-3,
        "ModulateAlpha parent paints descendant text even without GraphicsLayer on child"
    );
}
