//! A launch with no record of its first screen starts building the
//! pipelines every screen draws with, flat solid rects and text on whole
//! pixels, as its renderer starts, while the first screen composes: its
//! first frame finds them built.

use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_ui_graphics::{Color, GraphicsLayer, Rect, Size};

use crate::{shared_test_support, support};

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
    let off_frame_before = cranpose_render_wgpu::pipelines_created_off_frame();
    support::capture_graph(&mut renderer, &empty, WIDTH, HEIGHT);
    assert!(
        !renderer.has_pending_background_work(),
        "an empty page with no record must not queue unused warm-up work"
    );
    support::wait_for_background_compiler_idle();
    assert_eq!(
        cranpose_render_wgpu::pipelines_created_off_frame(),
        off_frame_before,
        "an empty launch must compile zero unused pipelines"
    );
    let built = cranpose_render_wgpu::pipelines_created();
    let frame = support::capture_graph_settled(&mut renderer, &card_and_label(), WIDTH, HEIGHT);
    assert!(
        support::distinct_colors(&frame.pixels) > 3,
        "the card and the label show"
    );
    assert_eq!(
        cranpose_render_wgpu::pipelines_created(),
        built,
        "the first non-empty screen builds its rect and text pipelines off-frame"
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
    renderer.start_pending_background_work();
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
