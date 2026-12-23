//! A shape that replaces or erases does so as fallback triangles too, while
//! its own pipeline compiles.

use cranpose_render_common::{
    Renderer,
    graph::{LayerNode, RenderNode},
};
use cranpose_render_wgpu::{CapturedFrame, CompileHoldGuard, RenderStatsSnapshot};
use cranpose_ui_graphics::{BlendMode, Brush, Color, DrawPrimitive, Rect};

use crate::support;

const SIZE: u32 = 32;
const BLUE: Color = Color(0.0, 0.0, 1.0, 1.0);
const HALF_RED: Color = Color(1.0, 0.0, 0.0, 0.5);

fn blended(blend_mode: BlendMode, brush: Brush) -> RenderNode {
    let rect = Rect {
        x: 8.0,
        y: 8.0,
        width: 16.0,
        height: 16.0,
    };
    let shape = DrawPrimitive::Rect {
        rect,
        brush,
        stroke: None,
    };
    support::draw_node(
        DrawPrimitive::Blend {
            primitive: Box::new(shape),
            blend_mode,
        },
        None,
    )
}

// A blue page under a shape painted with `brush`.
fn page(blend_mode: BlendMode, brush: Brush) -> LayerNode {
    let whole = Rect {
        x: 0.0,
        y: 0.0,
        width: SIZE as f32,
        height: SIZE as f32,
    };
    let children = vec![support::solid_rect(whole, BLUE), blended(blend_mode, brush)];
    support::page_graph(SIZE, SIZE, children)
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

fn center(frame: &CapturedFrame) -> [u8; 4] {
    let at = (SIZE as usize / 2 * SIZE as usize + SIZE as usize / 2) * 4;
    frame.pixels[at..at + 4].try_into().expect("a pixel")
}

#[test]
fn a_shape_replaces_and_erases_as_triangles_too() {
    for blend_mode in [BlendMode::Src, BlendMode::DstOut] {
        let mut renderer =
            support::headless_renderer_compiling_in_background().expect("GPU required");
        // A first shape of the blend mode brings the pipeline of its triangles.
        let solid = page(blend_mode, Brush::solid(HALF_RED));
        support::capture_graph_settled(&mut renderer, &solid, SIZE, SIZE);
        support::wait_for_background_compiler_idle();

        // A gradient of one colour has a pipeline of its own.
        let gradient = page(blend_mode, Brush::linear_gradient(vec![HALF_RED, HALF_RED]));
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
}

/// The first shape of a blend mode has no triangles of that mode yet. The
/// frame leaves it out. It must not paint a colour that the shape erases.
#[test]
fn the_first_shape_that_erases_paints_nothing() {
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    support::prime_mesh_fallback(&mut renderer, SIZE);
    let graph = page(BlendMode::DstOut, Brush::solid(HALF_RED));
    let (first, stats, last) = first_and_last(&mut renderer, &graph);
    assert_eq!(stats.placeholder_draws, 1, "{stats:?}");
    assert_eq!(center(&first), [0, 0, 255, 255], "the page shows");
    assert!(center(&last)[3].abs_diff(127) <= 1, "the shape erases half");
}
