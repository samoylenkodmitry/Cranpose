//! A shape that replaces or erases does so as fallback triangles too, while
//! its own pipeline compiles.

use cranpose_render_common::graph::LayerNode;
use cranpose_render_wgpu::{CapturedFrame, CompileHoldGuard, RenderStatsSnapshot};
use cranpose_ui_graphics::{BlendMode, Brush, Color, DrawPrimitive, Rect, ShadowPrimitive};

use crate::support;

const SIZE: u32 = 32;
const BLUE: Color = Color(0.0, 0.0, 1.0, 1.0);
const HALF_RED: Color = Color(1.0, 0.0, 0.0, 0.5);

const MIDDLE: Rect = Rect {
    x: 8.0,
    y: 8.0,
    width: 16.0,
    height: 16.0,
};

fn middle(brush: Brush) -> Box<DrawPrimitive> {
    Box::new(DrawPrimitive::Rect {
        rect: MIDDLE,
        brush,
        stroke: None,
    })
}

// A blue page under `primitive`.
fn page_under(primitive: DrawPrimitive) -> LayerNode {
    let whole = Rect {
        x: 0.0,
        y: 0.0,
        width: SIZE as f32,
        height: SIZE as f32,
    };
    let children = vec![
        support::solid_rect(whole, BLUE),
        support::draw_node(primitive, None),
    ];
    support::page_graph(SIZE, SIZE, children)
}

// A blue page under a shape painted with `brush`.
fn page(blend_mode: BlendMode, brush: Brush) -> LayerNode {
    page_under(DrawPrimitive::Blend {
        primitive: middle(brush),
        blend_mode,
    })
}

// The frame of `graph` before one of its pipelines lands, and the last one.
fn first_and_last(
    renderer: &mut support::LockedRenderer,
    graph: &LayerNode,
) -> (CapturedFrame, RenderStatsSnapshot, CapturedFrame) {
    let hold = CompileHoldGuard::install();
    let first = support::capture_graph(renderer, graph, SIZE, SIZE);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    drop(hold);
    let last = support::capture_graph_settled(renderer, graph, SIZE, SIZE);
    (first, stats, last)
}

// The pixel at `x` of the middle row.
fn pixel(frame: &CapturedFrame, x: usize) -> [u8; 4] {
    let at = (SIZE as usize / 2 * SIZE as usize + x) * 4;
    frame.pixels[at..at + 4].try_into().expect("a pixel")
}

fn center(frame: &CapturedFrame) -> [u8; 4] {
    pixel(frame, SIZE as usize / 2)
}

/// A page whose shape stands in as triangles, and draws as they do.
fn assert_stands_in(blend_mode: BlendMode, color: Color) {
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    // A first shape of the blend mode brings the pipeline of its triangles.
    let solid = page(blend_mode, Brush::solid(color));
    support::capture_graph_settled(&mut renderer, &solid, SIZE, SIZE);
    support::wait_for_background_compiler_idle();

    // A gradient of one colour has a pipeline of its own.
    let gradient = page(blend_mode, Brush::linear_gradient(vec![color, color]));
    let (first, stats, last) = first_and_last(&mut renderer, &gradient);
    assert!(
        stats.shape_pipeline_fallback_draws > 0 && stats.placeholder_draws == 0,
        "the shape stands in as triangles: {stats:?}"
    );
    let apart = support::pixels_differing_beyond(SIZE, &first.pixels, &last.pixels, 2);
    assert!(
        apart.is_empty(),
        "{blend_mode:?} triangles differ from the shape: {}",
        support::describe_differing(&apart)
    );
}

/// A page whose shape is left out until its pipeline lands. What lies below
/// it shows in its own colour.
fn assert_left_out(blend_mode: BlendMode) -> CapturedFrame {
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    support::prime_mesh_fallback(&mut renderer, SIZE);
    let graph = page(blend_mode, Brush::solid(HALF_RED));
    let (first, stats, last) = first_and_last(&mut renderer, &graph);
    assert_eq!(stats.placeholder_draws, 1, "{stats:?}");
    assert_eq!(center(&first), [0, 0, 255, 255], "the page shows");
    last
}

#[test]
fn a_shape_erases_as_triangles_too() {
    assert_stands_in(BlendMode::DstOut, HALF_RED);
}

#[test]
fn an_opaque_shape_replaces_as_triangles_too() {
    assert_stands_in(BlendMode::Src, Color(1.0, 0.0, 0.0, 1.0));
}

// The first shape that erases has no triangles that do.
#[test]
fn the_first_shape_that_erases_paints_nothing_before_it_erases() {
    let erased = assert_left_out(BlendMode::DstOut);
    assert!(
        center(&erased)[3].abs_diff(127) <= 1,
        "the shape erases half"
    );
}

#[test]
fn a_translucent_shape_that_replaces_never_mixes_with_the_page() {
    let replaced = assert_left_out(BlendMode::Src);
    assert_eq!(center(&replaced)[2], 0, "no blue stays");
}

// A shadow drawn before the shape that cuts its hole would darken the page that
// shows through the hole.
#[test]
fn a_shadow_waits_for_the_shape_that_cuts_its_hole() {
    let black = || middle(Brush::solid(Color::BLACK));
    let dropped = |cutout| {
        page_under(DrawPrimitive::Shadow(ShadowPrimitive::Drop {
            shape: black(),
            cutout,
            blur_radius: 4.0,
            blend_mode: BlendMode::SrcOver,
        }))
    };
    let inner = page_under(DrawPrimitive::Shadow(ShadowPrimitive::Inner {
        fill: black(),
        cutout: black(),
        blur_radius: 2.0,
        blend_mode: BlendMode::SrcOver,
        clip_rect: MIDDLE,
    }));
    for (label, shadow, beside) in [("drop", dropped(Some(black())), 6), ("inner", inner, 8)] {
        let mut renderer =
            support::headless_renderer_compiling_in_background().expect("GPU required");
        // A shadow without a hole brings the pipelines of the blur.
        support::capture_graph_settled(&mut renderer, &dropped(None), SIZE, SIZE);
        support::wait_for_background_compiler_idle();

        let (first, _, last) = first_and_last(&mut renderer, &shadow);
        let blue = [0, 0, 255, 255];
        assert_eq!(center(&first), blue, "{label}: the page shows");
        assert_eq!(center(&last), blue, "{label}: the hole shows it");
        assert_ne!(pixel(&last, beside), blue, "{label}: the shadow is drawn");
    }
}
