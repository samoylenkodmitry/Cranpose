use cranpose_core::NodeId;
use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_render_wgpu::GpuMemoryBudget;
use cranpose_ui_graphics::{
    Color, GraphicsLayer, LayerShape, Rect, RenderEffect, RoundedCornerShape,
};

use crate::{shared_test_support, support};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;

fn blur_scene(cards: u16) -> LayerNode {
    let mut nodes = Vec::with_capacity(usize::from(cards) + 1);
    nodes.push(support::solid_rect(
        Rect {
            x: 0.0,
            y: 0.0,
            width: 320.0,
            height: 240.0,
        },
        Color(0.06, 0.08, 0.11, 1.0),
    ));
    for i in 0..cards {
        let col = i % 4;
        let row = i / 4;
        let mut layer = shared_test_support::layer_node(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 64.0,
                height: 64.0,
            },
            ProjectiveTransform::translation(
                12.0 + f32::from(col) * 74.0,
                12.0 + f32::from(row) * 74.0,
            ),
            GraphicsLayer {
                render_effect: Some(RenderEffect::blur(6.0)),
                clip: true,
                shape: LayerShape::Rounded(RoundedCornerShape::uniform(10.0)),
                ..GraphicsLayer::default()
            },
            vec![support::solid_rect(
                Rect {
                    x: 8.0,
                    y: 8.0,
                    width: 48.0,
                    height: 48.0,
                },
                Color(0.2 + f32::from(i) * 0.06, 0.45, 0.85, 1.0),
            )],
        );
        layer.node_id = Some(NodeId(100 + usize::from(i)));
        nodes.push(RenderNode::Layer(Box::new(layer)));
    }
    support::page_graph(WIDTH, HEIGHT, nodes)
}

#[test]
fn budget_scales_with_process_limit_and_caps_at_desktop_ceiling() {
    assert_eq!(GpuMemoryBudget::from_process_limit(0).bytes(), 0);
    assert_eq!(
        GpuMemoryBudget::from_process_limit(113 * 1024 * 1024).bytes(),
        (113 * 1024 * 1024) / 8,
        "113 MiB iOS extension limit maps to one-eighth of the cap"
    );
    assert_eq!(
        GpuMemoryBudget::from_process_limit(177 * 1024 * 1024).bytes(),
        (177 * 1024 * 1024) / 8,
        "177 MiB iOS extension limit maps to one-eighth of the cap"
    );
    assert_eq!(
        GpuMemoryBudget::from_process_limit(16 * 1024 * 1024 * 1024).bytes(),
        256 * 1024 * 1024,
        "large host RAM caps at the 256 MiB ceiling"
    );
}

#[test]
fn tightening_shared_budget_trims_retained_pools_and_preserves_pixels() {
    let _lock = support::gpu_test_lock();
    let scene = blur_scene(12);
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let mut baseline_frame = None;
    for _ in 0..4 {
        baseline_frame = Some(support::capture_graph(&mut renderer, &scene, WIDTH, HEIGHT));
    }
    let baseline = baseline_frame.expect("captured baseline frame");
    let warmed = renderer.last_frame_stats().expect("warmed frame stats");
    let composition_bytes = u64::from(WIDTH) * u64::from(HEIGHT) * 4;
    let warmed_pooled = warmed.layer_cache_bytes.saturating_add(
        warmed
            .offscreen_pool_bytes
            .saturating_sub(composition_bytes),
    );
    assert!(
        warmed_pooled > 0,
        "warmed blur scene must populate pooled or cached GPU textures: {warmed:?}"
    );

    let half = GpuMemoryBudget::new(warmed_pooled / 2);
    renderer.set_memory_budget(half);
    assert_eq!(
        renderer.memory_budget(),
        half,
        "memory_budget reflects updated limit"
    );
    let half_frame = support::capture_graph(&mut renderer, &scene, WIDTH, HEIGHT);
    let after_half = renderer
        .last_frame_stats()
        .expect("stats after halving shared budget");
    let half_pooled = after_half.layer_cache_bytes.saturating_add(
        after_half
            .offscreen_pool_bytes
            .saturating_sub(composition_bytes),
    );
    assert!(
        half_pooled <= warmed_pooled,
        "halving shared budget must not grow retained pool bytes ({half_pooled} > {warmed_pooled}): {after_half:?}"
    );

    let zero = GpuMemoryBudget::new(0);
    renderer.set_memory_budget(zero);
    let zero_frame = support::capture_graph(&mut renderer, &scene, WIDTH, HEIGHT);
    let after_zero = renderer
        .last_frame_stats()
        .expect("stats under zero shared budget");
    drop(renderer);

    assert_eq!(
        after_zero.layer_cache_bytes, 0,
        "zero shared budget retains no cached layer bytes: {after_zero:?}"
    );
    assert_eq!(
        after_zero.layer_cache_size, 0,
        "zero shared budget retains no cached layers: {after_zero:?}"
    );
    assert!(
        after_zero.offscreen_pool_bytes <= composition_bytes,
        "zero shared budget drops pooled offscreen, transient and idle atlas textures (got {}, composition_bytes={composition_bytes}): {after_zero:?}",
        after_zero.offscreen_pool_bytes
    );

    support::assert_bytes_within(
        "half shared budget preserves rendered picture",
        WIDTH,
        &half_frame.pixels,
        &baseline.pixels,
        1,
    );
    support::assert_bytes_within(
        "zero shared budget preserves rendered picture",
        WIDTH,
        &zero_frame.pixels,
        &baseline.pixels,
        1,
    );
}
