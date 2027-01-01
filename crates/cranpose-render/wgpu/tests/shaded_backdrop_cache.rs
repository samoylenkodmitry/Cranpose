use cranpose_core::NodeId;
use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{CapturedFrame, RenderStatsSnapshot};
use cranpose_ui_graphics::{
    Color, GraphicsLayer, LiquidGlassRect, LiquidGlassSpec, Rect, RenderEffect, TileMode,
    liquid_glass_effect,
};

use crate::support;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;
const CONTENT: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: WIDTH as f32,
    height: HEIGHT as f32,
};

fn glass_effect(width: f32, height: f32, tint: Color) -> RenderEffect {
    let optical = liquid_glass_effect(
        &LiquidGlassRect {
            left: 0.0,
            top: 0.0,
            width,
            height,
            tint_color: tint,
        },
        &LiquidGlassSpec {
            corner_radius: 12.0,
            blur_radius: 0.0,
            ..LiquidGlassSpec::default()
        },
        width,
        height,
    );
    RenderEffect::blur_with_edge_treatment(8.0, TileMode::Mirror).then(optical)
}

fn glass_layer(
    node_id: usize,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    tint: Color,
    cache_policy: CachePolicy,
) -> RenderNode {
    let bounds = Rect {
        x: 0.0,
        y: 0.0,
        width,
        height,
    };
    RenderNode::Layer(Box::new(LayerNode {
        node_id: Some(NodeId(node_id)),
        size: bounds.size(),
        layer_bounds: Some(bounds),
        transform_to_parent: ProjectiveTransform::translation(x, y),
        graphics_layer: GraphicsLayer {
            backdrop_effect: Some(glass_effect(width, height, tint)),
            ..GraphicsLayer::default()
        }
        .into(),
        cache_policy,
        ..LayerNode::default()
    }))
}

fn striped_backdrop_scene(children: Vec<RenderNode>) -> LayerNode {
    scene_over(Color(0.12, 0.16, 0.24, 1.0), children)
}

fn scene_over(page: Color, children: Vec<RenderNode>) -> LayerNode {
    let mut nodes = vec![
        support::solid_rect(CONTENT, page),
        support::solid_rect(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 80.0,
                height: 60.0,
            },
            Color(0.88, 0.28, 0.22, 1.0),
        ),
        support::solid_rect(
            Rect {
                x: 80.0,
                y: 60.0,
                width: 80.0,
                height: 60.0,
            },
            Color(0.20, 0.72, 0.44, 1.0),
        ),
    ];
    nodes.extend(children);
    LayerNode {
        size: CONTENT.size(),
        layer_bounds: Some(CONTENT),
        children: nodes,
        ..LayerNode::default()
    }
}

fn draw(
    renderer: &mut support::LockedRenderer,
    graph: &LayerNode,
) -> (CapturedFrame, RenderStatsSnapshot) {
    renderer.scene_mut().describe(graph);
    let frame = renderer
        .capture_frame(WIDTH, HEIGHT)
        .expect("shaded backdrop capture should succeed");
    let stats = renderer.last_frame_stats().expect("frame stats");
    (frame, stats)
}

#[test]
fn overlapping_resting_glass_backdrops_promote_without_cascading_misses() {
    let Ok(mut cached) = support::headless_renderer() else {
        return;
    };
    let blue = Color(0.20, 0.50, 0.95, 0.28);
    let amber = Color(0.95, 0.68, 0.18, 0.28);
    let scene = |policy| {
        striped_backdrop_scene(vec![
            glass_layer(10, 12.0, 12.0, 80.0, 56.0, blue, policy),
            glass_layer(11, 44.0, 28.0, 80.0, 56.0, amber, policy),
        ])
    };
    let graph = scene(CachePolicy::Auto);
    let (cold, _) = draw(&mut cached, &graph);
    let mut saw_unbaked_hit = false;
    let mut steady = cold.clone();
    for frame_index in 1..8_u32 {
        let (frame, stats) = draw(&mut cached, &graph);
        assert_eq!(
            stats.blur_passes, 0,
            "frame {frame_index} must not re-blur overlapping resting glass: {stats:?}"
        );
        assert_eq!(
            stats.layer_cache_misses, 0,
            "frame {frame_index} must not cascade backdrop cache misses: {stats:?}"
        );
        assert!(
            stats.layer_cache_hits >= 2,
            "frame {frame_index} must hit both cached backdrops: {stats:?}"
        );
        if frame_index == 1 && stats.shader_pixels > 0 {
            saw_unbaked_hit = true;
        }
        if frame_index >= 5 {
            assert_eq!(
                stats.shader_pixels, 0,
                "frame {frame_index} must replay baked glass as plain blits: {stats:?}"
            );
        }
        steady = frame;
    }
    assert!(
        saw_unbaked_hit,
        "overlapping glass should run the backdrop shader before warmup admission completes"
    );
    support::assert_same_bytes(
        "steady baked overlapping glass vs cold",
        WIDTH,
        &steady.pixels,
        &cold.pixels,
    );
    let mut fresh = support::LockedRenderer::beside_locked().expect("reference renderer");
    let (reference, _) = draw(&mut fresh, &scene(CachePolicy::None));
    support::assert_same_bytes(
        "steady baked overlapping glass vs uncached",
        WIDTH,
        &steady.pixels,
        &reference.pixels,
    );
}

#[test]
fn resting_glass_tint_change_updates_baked_pixels() {
    let Ok(mut cached) = support::headless_renderer() else {
        return;
    };
    let blue = Color(0.15, 0.35, 0.95, 0.35);
    let amber = Color(0.95, 0.55, 0.10, 0.35);
    let scene = |tint, policy| {
        striped_backdrop_scene(vec![glass_layer(20, 24.0, 20.0, 96.0, 64.0, tint, policy)])
    };
    let blue_graph = scene(blue, CachePolicy::Auto);
    let (mut baked_blue, mut baked_stats) = draw(&mut cached, &blue_graph);
    for _ in 0..5 {
        (baked_blue, baked_stats) = draw(&mut cached, &blue_graph);
    }
    assert_eq!(
        baked_stats.shader_pixels, 0,
        "resting glass must be baked before changing tint: {baked_stats:?}"
    );
    let (updated, _) = draw(&mut cached, &scene(amber, CachePolicy::Auto));
    assert_ne!(
        baked_blue.pixels, updated.pixels,
        "changing glass tint must invalidate the baked shaded backdrop"
    );
    let mut fresh = support::LockedRenderer::beside_locked().expect("reference renderer");
    let (reference, _) = draw(&mut fresh, &scene(amber, CachePolicy::None));
    support::assert_same_bytes(
        "updated glass tint vs uncached",
        WIDTH,
        &updated.pixels,
        &reference.pixels,
    );
}

// A tenth lies half way between two bytes: a clear takes the upper one, and the
// blend of some GPUs the lower one.
#[test]
fn baked_glass_shows_the_page_in_the_colour_it_clears_to() {
    let Ok(mut cached) = support::headless_renderer() else {
        return;
    };
    let glass = glass_layer(
        30,
        24.0,
        20.0,
        96.0,
        64.0,
        Color(0.20, 0.50, 0.95, 0.28),
        CachePolicy::Auto,
    );
    let graph = scene_over(Color(0.1, 0.1, 0.1, 1.0), vec![glass]);
    let (cold, _) = draw(&mut cached, &graph);
    let (mut baked, mut stats) = draw(&mut cached, &graph);
    for _ in 0..5 {
        (baked, stats) = draw(&mut cached, &graph);
    }
    assert_eq!(stats.shader_pixels, 0, "the glass is baked: {stats:?}");
    support::assert_same_bytes("baked glass vs cold", WIDTH, &baked.pixels, &cold.pixels);
}
