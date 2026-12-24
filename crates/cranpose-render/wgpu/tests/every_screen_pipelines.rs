//! A launch with no record of its first screen starts building the
//! pipelines every screen draws with, flat solid rects and text on whole
//! pixels, as its renderer starts, while the first screen composes: its
//! first frame finds them built. As that frame starts, it queues the
//! pipelines its scene draws with, and none it does not draw.

use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_render_wgpu::{pipelines_created, pipelines_created_off_frame};
use cranpose_ui_graphics::{Color, GraphicsLayer, LayerShape, Rect, RoundedCornerShape, Size};

use crate::{instant_draws, shared_test_support, support};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 48;

/// A cleared page with `children` on it.
fn page(children: Vec<RenderNode>) -> LayerNode {
    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let mut nodes = vec![support::solid_rect(frame, Color::BLACK)];
    nodes.extend(children);
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        nodes,
    )
}

/// A card and a label beside it.
fn card_and_label() -> LayerNode {
    page(vec![
        support::solid_rect(
            Rect {
                x: 4.0,
                y: 4.0,
                width: 40.0,
                height: 40.0,
            },
            Color(0.9, 0.2, 0.2, 1.0),
        ),
        support::text_node(
            7,
            "Cranpose",
            Rect {
                x: 52.0,
                y: 12.0,
                width: 100.0,
                height: 24.0,
            },
            16.0,
        ),
    ])
}

#[test]
fn a_launch_with_no_record_finds_its_rect_and_text_pipelines_built() {
    if support::run_without_requested_warm_ups(
        "every_screen_pipelines::a_launch_with_no_record_finds_its_rect_and_text_pipelines_built",
    ) {
        return;
    }
    let Ok(mut renderer) = support::headless_renderer_compiling_in_background() else {
        return;
    };
    let empty = shared_test_support::layer_node(
        Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32)),
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        Vec::new(),
    );
    // A frame of an empty page builds what every capture draws with.
    support::capture_graph(&mut renderer, &empty, WIDTH, HEIGHT);
    support::wait_for_background_compiler_idle();
    let built = pipelines_created();
    let frame = support::capture_graph(&mut renderer, &card_and_label(), WIDTH, HEIGHT);
    assert!(
        support::distinct_colors(&frame.pixels) > 3,
        "the card and the label show"
    );
    let stats = renderer.last_frame_stats().expect("frame statistics");
    assert_eq!(
        (stats.placeholder_draws, stats.instant_draws),
        (0, 0),
        "the frame drew its rect and its text with their own pipelines: {stats:?}"
    );
    assert_eq!(
        pipelines_created(),
        built,
        "the frame drew its rect and its text with pipelines built before it"
    );
}

// Even when a fresh renderer's first frame demands many uncompiled runtime
// shaders ahead of the text pass, horizontal text glyphs still compile on the
// stand-in lane and show ahead of those shaders.
#[test]
fn cold_glyphs_show_before_all_runtime_shaders_compile() {
    let Ok(mut renderer) = support::headless_renderer_compiling_in_background() else {
        return;
    };
    let mut children = crate::offscreen_shader_layers::distinct_offscreen_shader_cells(6, 24);
    children.push(support::text_node(
        19,
        "QWERTY",
        Rect {
            x: 12.0,
            y: 12.0,
            width: 120.0,
            height: 24.0,
        },
        16.0,
    ));
    let scene = page(children);
    support::capture_graph(&mut renderer, &scene, WIDTH, HEIGHT);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let frame = support::capture_graph(&mut renderer, &scene, WIDTH, HEIGHT);
        let bright_glyph_pixels = frame
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 180 && px[1] > 180 && px[2] > 180)
            .count();
        if bright_glyph_pixels > 20 {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "text glyphs never appeared (bright pixels={bright_glyph_pixels})"
        );
        support::pause(std::time::Duration::from_millis(5));
    }
}

// The record a launch with no record leaves names the text its first screen
// drew, although setup built that pipeline before the text asked for it: the
// next launch builds it before its first frame, which draws the text with it.
#[cfg(all(not(target_arch = "wasm32"), feature = "test-support"))]
#[test]
fn a_relaunch_finds_the_text_pipeline_its_first_launch_drew_with_built() {
    // Held for both launches: a test between them would leave its own records
    // in the file.
    let _lock = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("relaunch-text.bin");
    let start = support::LockedRenderer::beside_locked_compiling_in_background;
    let Ok(mut first) = start() else {
        return;
    };
    support::capture_graph_settled(&mut first, &card_and_label(), WIDTH, HEIGHT);
    drop(first);
    support::wait_for_background_compiler_idle();
    let mut relaunch = start().expect("GPU required");
    support::capture_graph(&mut relaunch, &page(Vec::new()), WIDTH, HEIGHT);
    support::wait_for_background_compiler_idle();
    support::capture_graph(&mut relaunch, &card_and_label(), WIDTH, HEIGHT);
    let stats = relaunch.last_frame_stats().expect("frame statistics");
    drop(relaunch);
    assert_eq!(
        (stats.placeholder_draws, stats.instant_draws),
        (0, 0),
        "the relaunch drew its text with the pipeline its record names: {stats:?}"
    );
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

// The pipelines a launch with no record builds, past its setup's, while
// frames draw `first` and then `scene` until nothing more lands. The caller
// holds the GPU lock: the counters are the process's.
fn builds_drawing(first: &LayerNode, scene: &LayerNode) -> u64 {
    let mut renderer =
        support::LockedRenderer::beside_locked_compiling_in_background().expect("GPU required");
    support::wait_for_background_compiler_idle();
    let before = pipelines_created() + pipelines_created_off_frame();
    support::capture_graph(&mut renderer, first, WIDTH, HEIGHT);
    support::capture_graph_settled(&mut renderer, scene, WIDTH, HEIGHT);
    support::wait_for_background_compiler_idle();
    support::capture_graph_settled(&mut renderer, scene, WIDTH, HEIGHT);
    drop(renderer);
    pipelines_created() + pipelines_created_off_frame() - before
}

// A launch whose first frame draws `scene` builds what a launch that draws
// it in a later frame builds: the pipelines its first frame queues ahead
// are ones the scene draws with.
fn assert_first_scene_builds_only_what_it_draws(scene: &LayerNode) {
    let _lock = support::gpu_test_lock();
    let first = builds_drawing(scene, scene);
    let later = builds_drawing(&page(Vec::new()), scene);
    assert_eq!(
        first, later,
        "a first frame queued pipelines its scene does not draw: {first} built, {later} drawn"
    );
}

#[test]
fn a_first_scene_of_text_turned_in_place_builds_only_what_it_draws() {
    let label = support::text_node(3, "Turn", rect(0.0, 0.0, 48.0, 18.0), 12.0);
    let turned = GraphicsLayer {
        rotation_z: 10.0,
        ..GraphicsLayer::default()
    };
    assert_first_scene_builds_only_what_it_draws(&page(vec![instant_draws::layer(
        rect(8.0, 12.0, 48.0, 18.0),
        turned,
        vec![label],
    )]));
}

#[test]
fn a_first_scene_of_translucent_cards_builds_only_what_it_draws() {
    let faded = GraphicsLayer {
        alpha: 0.7,
        ..GraphicsLayer::default()
    };
    let rounded = GraphicsLayer {
        clip: true,
        shape: LayerShape::Rounded(RoundedCornerShape::uniform(6.0)),
        ..faded.clone()
    };
    assert_first_scene_builds_only_what_it_draws(&page(vec![
        instant_draws::card(rect(4.0, 4.0, 64.0, 40.0), faded, "Fade"),
        instant_draws::card(rect(88.0, 4.0, 64.0, 40.0), rounded, "Round"),
    ]));
}

#[test]
fn a_first_scene_of_images_and_a_lifted_card_builds_only_what_it_draws() {
    let lifted = GraphicsLayer {
        shadow_elevation: 6.0,
        ..GraphicsLayer::default()
    };
    assert_first_scene_builds_only_what_it_draws(&page(vec![
        instant_draws::images(),
        instant_draws::card(rect(100.0, 10.0, 40.0, 24.0), lifted, "Lift"),
    ]));
}
