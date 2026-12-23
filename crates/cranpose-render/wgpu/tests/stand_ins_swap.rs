// When a draw leaves its stand-in for its own pipeline, on a launch whose
// pipelines land one after another: as soon as that pipeline lands in a frame
// that draws anyway, and never through a frame drawn for one landing alone.

use std::{
    sync::MutexGuard,
    time::{Duration, Instant},
};

use cranpose_core::NodeId;
use cranpose_render_common::{
    Renderer as _,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{
    CompileHoldGuard, CompileHoldPoint, RenderStatsSnapshot, background_compiles_in_flight,
};
use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, DrawPrimitive, GraphicsLayer, Rect, RenderEffect, Stroke,
};

use crate::{
    frames_while_compiling, instant_draws, shared_test_support,
    support::{self, LockedRenderer},
};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 96;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

// A round outline. No launch builds the pipeline of strokes before a scene
// draws one, and no pass lays a translucent shape down first.
fn outline(area: Rect) -> RenderNode {
    let primitive = DrawPrimitive::RoundRect {
        rect: area,
        brush: Brush::solid(Color(0.9, 0.5, 0.2, 0.5)),
        radii: CornerRadii::uniform(6.0),
        stroke: Some(Stroke::new(3.0)),
    };
    support::draw_node(primitive, None)
}

// A label within an outline, `more` over both.
fn outlined_label(more: Vec<RenderNode>) -> LayerNode {
    let mut nodes = vec![
        outline(rect(8.0, 8.0, 60.0, 30.0)),
        support::text_node(1, "Label", rect(12.0, 12.0, 56.0, 22.0), 14.0),
    ];
    nodes.extend(more);
    support::page_graph(WIDTH, HEIGHT, nodes)
}

// A turned card the renderer keeps, with an outline and a label of its own.
fn kept_card() -> RenderNode {
    turned_card(
        NodeId(3),
        vec![
            outline(rect(0.0, 0.0, 64.0, 44.0)),
            support::text_node(2, "Card", rect(6.0, 10.0, 52.0, 20.0), 14.0),
        ],
    )
}

fn turned_card(id: NodeId, children: Vec<RenderNode>) -> RenderNode {
    let mut card = shared_test_support::layer_node(
        rect(80.0, 30.0, 64.0, 44.0),
        ProjectiveTransform::identity(),
        GraphicsLayer {
            alpha: 0.7,
            rotation_z: 12.0,
            ..GraphicsLayer::default()
        },
        children,
    );
    card.node_id = Some(id);
    card.cache_policy = CachePolicy::Auto;
    RenderNode::Layer(Box::new(card))
}

// A relaunch after its first screen, a shadowed rect. The pipelines recorded
// by the launch before landed ahead of the first frame, so no frame missed a
// shape's pipeline. None is built for a text or an outline.
fn launch() -> (
    MutexGuard<'static, ()>,
    support::TempCacheToggle,
    LockedRenderer,
) {
    let lock = support::gpu_test_lock();
    let cache = support::TempCacheToggle::new("stand-ins-swap.bin");
    let start = || LockedRenderer::beside_locked_compiling_in_background().expect("GPU required");
    instant_draws::seed_first_screen_of_a_rect(start());
    let mut renderer = start();
    support::wait_for_background_compiler_idle();
    let shadowed = instant_draws::layer(
        rect(112.0, 8.0, 36.0, 20.0),
        GraphicsLayer {
            shadow_elevation: 8.0,
            ..GraphicsLayer::default()
        },
        vec![support::solid_rect(
            rect(0.0, 0.0, 36.0, 20.0),
            Color(0.8, 0.8, 0.9, 1.0),
        )],
    );
    let screen = support::page_graph(WIDTH, HEIGHT, vec![shadowed]);
    support::capture_graph_settled(&mut renderer, &screen, WIDTH, HEIGHT);
    support::wait_for_background_compiler_idle();
    (lock, cache, renderer)
}

fn hold_shapes() -> CompileHoldGuard {
    CompileHoldGuard::install_at(CompileHoldPoint::Shape, usize::MAX)
}

// Waits until the only builds left are the shapes that `shapes` holds.
fn wait_for_the_other_builds(shapes: &CompileHoldGuard) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let left = || (background_compiles_in_flight() as u64, shapes.held_builds());
    while left().0 != left().1 || left().1 == 0 {
        assert!(
            Instant::now() < deadline,
            "builds in flight and held shape builds: {:?}",
            left()
        );
        std::thread::yield_now();
    }
}

fn stats(renderer: &LockedRenderer) -> RenderStatsSnapshot {
    renderer.last_frame_stats().expect("frame statistics")
}

fn capture(renderer: &mut LockedRenderer, graph: &LayerNode) -> (Vec<u8>, RenderStatsSnapshot) {
    let frame = support::capture_graph(renderer, graph, WIDTH, HEIGHT);
    (frame.pixels, stats(renderer))
}

// The first frame of `graph`, drawn before a pipeline of it lands. Its text
// and its shape both stand in.
fn first_frame(renderer: &mut LockedRenderer, graph: &LayerNode) -> (Vec<u8>, RenderStatsSnapshot) {
    let hold = CompileHoldGuard::install();
    let (pixels, first) = capture(renderer, graph);
    drop(hold);
    assert!(
        first.instant_draws > 0 && first.shape_pipeline_fallback_draws > 0,
        "the text and the shape stand in: {first:?}"
    );
    (pixels, first)
}

// Asserts no pixel of `mixed`, a frame that draws some of its scene through
// stand-ins, leaves the range between `first`, all stand-ins, and `last`, none:
// no gap or seam shows where the two kinds meet.
fn assert_between(mixed: &[u8], first: &[u8], last: &[u8]) {
    const ROUNDING: u8 = 2;
    let outside = mixed
        .iter()
        .zip(first.iter().zip(last))
        .filter(|&(&mixed, (&first, &last))| {
            mixed < first.min(last).saturating_sub(ROUNDING)
                || mixed > first.max(last).saturating_add(ROUNDING)
        })
        .count();
    assert_eq!((outside, mixed.len()), (0, first.len()), "bytes outside");
}

#[test]
fn the_first_new_shape_after_a_relaunch_draws_as_triangles() {
    let (_lock, _cache, mut renderer) = launch();
    let (_, first) = first_frame(&mut renderer, &outlined_label(Vec::new()));
    drop(renderer);
    assert_eq!(first.placeholder_draws, 0, "no draw is left out: {first:?}");
}

#[test]
fn text_takes_its_pipeline_while_a_shape_still_stands_in() {
    let scene = outlined_label(Vec::new());
    let (_lock, _cache, mut renderer) = launch();
    let shapes = hold_shapes();
    let (first, _) = first_frame(&mut renderer, &scene);
    wait_for_the_other_builds(&shapes);

    let (pixels, mixed) = capture(&mut renderer, &scene);
    assert_eq!(
        mixed.instant_draws, 0,
        "the text's pipeline landed, so the text draws with it: {mixed:?}"
    );
    assert!(
        mixed.shape_pipeline_fallback_draws > 0,
        "the shape's pipeline still compiles: {mixed:?}"
    );
    assert_eq!(mixed.placeholder_draws, 0, "no draw is left out: {mixed:?}");

    drop(shapes);
    support::wait_for_background_compiler_idle();
    let (last, settled) = capture(&mut renderer, &scene);
    drop(renderer);
    assert_between(&pixels, &first, &last);
    assert_eq!(
        (settled.instant_draws, settled.shape_pipeline_fallback_draws),
        (0, 0),
        "nothing stands in once every pipeline landed: {settled:?}"
    );
    let mut reference = LockedRenderer::beside_locked().expect("GPU required");
    let expected = support::capture_graph_settled(&mut reference, &scene, WIDTH, HEIGHT);
    drop(reference);
    support::assert_same_bytes("the last frame", WIDTH, &last, &expected.pixels);
}

// A scene whose first frame leaves `effect` out appears whole in one frame.
fn assert_left_out_until_the_last_landing(effect: RenderNode) {
    let scene = outlined_label(vec![effect]);
    let (_lock, _cache, mut renderer) = launch();
    let shapes = hold_shapes();
    let (_, first) = first_frame(&mut renderer, &scene);
    assert!(
        first.placeholder_draws > 0,
        "the effect is left out: {first:?}"
    );
    wait_for_the_other_builds(&shapes);

    let (_, mixed) = capture(&mut renderer, &scene);
    assert_eq!(
        mixed.placeholder_draws, first.placeholder_draws,
        "the effect waits for the outline's pipeline: {mixed:?}"
    );

    drop(shapes);
    support::wait_for_background_compiler_idle();
    let (_, settled) = capture(&mut renderer, &scene);
    drop(renderer);
    assert_eq!(
        (
            settled.placeholder_draws,
            settled.shape_pipeline_fallback_draws
        ),
        (0, 0),
        "the effect and the outline change in one frame: {settled:?}"
    );
}

#[test]
fn a_shader_pane_left_out_appears_with_the_scenes_last_pipeline() {
    assert_left_out_until_the_last_landing(frames_while_compiling::shader_pane());
}

#[test]
fn a_blurred_layer_left_out_appears_with_the_scenes_last_pipeline() {
    assert_left_out_until_the_last_landing(instant_draws::layer(
        rect(96.0, 50.0, 40.0, 30.0),
        GraphicsLayer {
            render_effect: Some(RenderEffect::blur(4.0)),
            ..GraphicsLayer::default()
        },
        vec![support::solid_rect(
            rect(8.0, 8.0, 24.0, 14.0),
            Color(0.2, 0.7, 0.9, 1.0),
        )],
    ));
}

#[test]
fn a_still_screen_draws_once_for_all_the_pipelines_it_stands_in_for() {
    let (_lock, _cache, mut renderer) = launch();
    let device = renderer.try_device().expect("device").clone();
    let (texture, view) = support::swapchain_target(&device, WIDTH, HEIGHT);
    renderer.scene_mut().describe(&outlined_label(Vec::new()));
    let draw = |renderer: &mut LockedRenderer, image_kept: bool| {
        support::draw_settled(renderer, |renderer| {
            renderer.render_swapchain_image_for_tests(&texture, &view, 0, 1, image_kept)
        })
        .expect("draw frame");
        stats(renderer)
    };
    let shapes = hold_shapes();
    let hold = CompileHoldGuard::install();
    let first = draw(&mut renderer, false);
    drop(hold);
    assert!(first.instant_draws > 0, "the text stands in: {first:?}");
    wait_for_the_other_builds(&shapes);
    for _ in 0..3 {
        let still = draw(&mut renderer, true);
        assert_eq!(
            still.pass_count, 0,
            "the text's landing alone draws no frame: {still:?}"
        );
    }

    drop(shapes);
    support::wait_for_background_compiler_idle();
    let landed = draw(&mut renderer, true);
    let after = draw(&mut renderer, true);
    drop(renderer);
    assert!(
        landed.pass_count > 0
            && landed.instant_draws == 0
            && landed.shape_pipeline_fallback_draws == 0,
        "one frame draws everything with its own pipelines: {landed:?}"
    );
    assert_eq!(after.pass_count, 0, "the screen is still again: {after:?}");
}

#[test]
fn a_kept_layer_is_filled_once_more_for_all_the_pipelines_it_stands_in_for() {
    let scene = outlined_label(vec![kept_card()]);
    let (_lock, _cache, mut renderer) = launch();
    // The pipeline that draws a kept card lands ahead: a pool with one warm-up
    // thread would build it only after the shape held there.
    let plain = vec![support::solid_rect(
        rect(0.0, 0.0, 64.0, 44.0),
        Color(0.3, 0.6, 0.4, 1.0),
    )];
    let plain_card = support::page_graph(WIDTH, HEIGHT, vec![turned_card(NodeId(4), plain)]);
    support::capture_graph_settled(&mut renderer, &plain_card, WIDTH, HEIGHT);
    for _ in 0..3 {
        capture(&mut renderer, &plain_card);
    }
    support::wait_for_background_compiler_idle();
    let shapes = hold_shapes();
    let (first, _) = first_frame(&mut renderer, &scene);
    // The layer cache keeps a layer from its second sight on.
    let hold = CompileHoldGuard::install();
    capture(&mut renderer, &scene);
    let (_, kept) = capture(&mut renderer, &scene);
    drop(hold);
    assert!(kept.layer_cache_hits > 0, "the card is kept: {kept:?}");
    wait_for_the_other_builds(&shapes);

    let (pixels, mixed) = capture(&mut renderer, &scene);
    assert_eq!(
        (mixed.layer_cache_hits, mixed.layer_cache_misses),
        (kept.layer_cache_hits, 0),
        "the card stays kept while one of its pipelines compiles: {mixed:?}"
    );

    drop(shapes);
    support::wait_for_background_compiler_idle();
    let (_, landed) = capture(&mut renderer, &scene);
    let (last, after) = capture(&mut renderer, &scene);
    drop(renderer);
    assert_between(&pixels, &first, &last);
    assert!(
        landed.layer_cache_misses > 0,
        "the card is filled with its own pipelines: {landed:?}"
    );
    assert_eq!(
        after.layer_cache_misses, 0,
        "one fill ends the card's stand-ins: {after:?}"
    );
    let mut reference = LockedRenderer::beside_locked().expect("GPU required");
    let expected = support::capture_graph_settled(&mut reference, &scene, WIDTH, HEIGHT);
    drop(reference);
    support::assert_same_bytes("the last frame", WIDTH, &last, &expected.pixels);
}
