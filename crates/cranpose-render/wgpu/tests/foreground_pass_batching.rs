// Isolated foreground layers and their cache fills batch into shared render
// passes per dependency level instead of encoding one render pass per layer,
// preserving identical rendered pixels across every path.

use std::time::{Duration, Instant};

use cranpose_core::NodeId;
use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
    layer_transform::layer_transform_to_parent,
};
use cranpose_render_wgpu::WgpuRenderer;
use cranpose_ui_graphics::{
    Color, CompositingStrategy, GraphicsLayer, Point, RUNTIME_SHADER_PRELUDE_WGSL, Rect,
    RenderEffect, RuntimeShader, ShaderPlaceholder, TileMode,
};

use crate::{shared_test_support, support};

pub(crate) const WIDTH: u32 = 288;
pub(crate) const HEIGHT: u32 = 180;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn key_shader(index: u32) -> RuntimeShader {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // foreground batch key shader pid={}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let edge = min(min(input.uv.x, 1.0 - input.uv.x), min(input.uv.y, 1.0 - input.uv.y));
             let rim = select(0.15, 0.9, edge > 0.12);
             return vec4<f32>(u[0u].x * rim, u[0u].y * rim, 0.75 * rim, 1.0);
         }}",
        std::process::id()
    ));
    shader.set_float4(
        0,
        ((index % 9) as f32 + 1.0) / 10.0,
        ((index / 9) as f32 + 1.0) / 6.0,
        0.0,
        0.0,
    );
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color(0.2, 0.2, 0.2, 1.0),
        shape: None,
    }));
    shader.set_position_independent(true);
    shader
}

#[derive(Clone, Copy)]
enum BatchedMode {
    Batched,
    Standalone,
}

fn tint_shader(index: u32, mode: BatchedMode) -> RuntimeShader {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // foreground batch tint shader pid={}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let dims = vec2<f32>(textureDimensions(input_texture));
             let region = u[59u];
             var uv = input.uv;
             if (region.z > 0.0 && region.w > 0.0) {{
                 let half_px = vec2<f32>(0.5) / region.zw;
                 let clamped = clamp(input.uv, half_px, vec2<f32>(1.0) - half_px);
                 uv = (region.xy + clamped * region.zw) / dims;
             }}
             let src = textureSampleLevel(input_texture, input_sampler, uv, 0.0);
             let tinted = vec4<f32>(src.g * u[0u].x, src.r * u[0u].y, src.b, src.a);
             return tinted * u[63u].z;
         }}",
        std::process::id()
    ));
    shader.set_float4(
        0,
        0.4 + ((index % 6) as f32) * 0.1,
        0.4 + ((index / 6) as f32) * 0.1,
        0.0,
        0.0,
    );
    shader.set_position_independent(true);
    shader.set_batched_source(matches!(mode, BatchedMode::Batched));
    shader
}

fn offscreen_keys_graph(count: u32, strategy: CompositingStrategy) -> LayerNode {
    let mut children = Vec::with_capacity(count as usize + 1);
    children.push(support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.05, 0.05, 0.08, 1.0),
    ));
    let cols = 9_u32;
    for i in 0..count {
        let x = 6.0 + (i % cols) as f32 * 31.0;
        let y = 6.0 + (i / cols) as f32 * 34.0;
        let mut node = shared_test_support::layer_node(
            rect(0.0, 0.0, 26.0, 28.0),
            ProjectiveTransform::translation(x, y),
            GraphicsLayer {
                render_effect: Some(RenderEffect::runtime_shader(key_shader(i))),
                compositing_strategy: strategy,
                ..GraphicsLayer::default()
            },
            Vec::new(),
        );
        node.isolation.explicit_offscreen = strategy == CompositingStrategy::Offscreen;
        node.cache_policy = if node.isolation.explicit_offscreen {
            CachePolicy::Offscreen
        } else {
            CachePolicy::Auto
        };
        children.push(RenderNode::Layer(Box::new(node)));
    }
    support::page_graph(WIDTH, HEIGHT, children)
}

fn foreground_shader_cards_graph(
    count: u32,
    rotation_z: f32,
    alpha: f32,
    mode: BatchedMode,
) -> LayerNode {
    let mut children = Vec::with_capacity(count as usize + 1);
    children.push(support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.06, 0.07, 0.09, 1.0),
    ));
    let cols = 9_u32;
    for i in 0..count {
        let x = 8.0 + (i % cols) as f32 * 30.0;
        let y = 8.0 + (i / cols) as f32 * 40.0;
        let base_color = Color(
            0.25 + ((i % 5) as f32) * 0.15,
            0.20 + (((i + 2) % 5) as f32) * 0.15,
            0.30 + ((i / 9) as f32) * 0.15,
            1.0,
        );
        let badge_color = Color(0.95, 0.85, 0.25, 1.0);
        let layer = GraphicsLayer {
            alpha,
            rotation_z,
            render_effect: Some(RenderEffect::runtime_shader(tint_shader(i, mode))),
            ..GraphicsLayer::default()
        };
        let bounds = rect(0.0, 0.0, 24.0, 32.0);
        let transform = ProjectiveTransform::translation(x, y).then(layer_transform_to_parent(
            bounds,
            Point::new(12.0, 16.0),
            &layer,
        ));
        let mut card = shared_test_support::layer_node(
            bounds,
            transform,
            layer,
            vec![
                support::solid_rect(rect(0.0, 0.0, 24.0, 32.0), base_color),
                support::solid_rect(rect(4.0, 5.0, 14.0, 10.0), badge_color),
            ],
        );
        card.node_id = Some(NodeId(1000 + i as usize));
        card.cache_policy = CachePolicy::Offscreen;
        children.push(RenderNode::Layer(Box::new(card)));
    }
    support::page_graph(WIDTH, HEIGHT, children)
}

#[derive(Clone, Copy)]
pub(crate) struct BlurSpec {
    pub(crate) radius: f32,
    pub(crate) edge: TileMode,
}

pub(crate) fn blur_card(index: u32, spec: BlurSpec) -> RenderNode {
    let cols = 8_u32;
    let x = 10.0 + (index % cols) as f32 * 34.0;
    let y = 10.0 + (index / cols) as f32 * 40.0;
    let fill = Color(
        0.2 + ((index % 4) as f32) * 0.2,
        0.3 + (((index / 4) % 4) as f32) * 0.15,
        0.85 - ((index % 3) as f32) * 0.2,
        1.0,
    );
    let mut card = shared_test_support::layer_node(
        rect(x, y, 24.0, 28.0),
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: Some(RenderEffect::blur_with_edge_treatment(
                spec.radius,
                spec.edge,
            )),
            ..GraphicsLayer::default()
        },
        vec![
            support::solid_rect(rect(2.0, 2.0, 20.0, 24.0), fill),
            support::solid_rect(rect(7.0, 8.0, 10.0, 10.0), Color::WHITE),
        ],
    );
    card.node_id = Some(NodeId(2000 + index as usize));
    card.cache_policy = CachePolicy::Offscreen;
    RenderNode::Layer(Box::new(card))
}

fn nested_card(index: u32) -> RenderNode {
    let cols = 8_u32;
    let x = 8.0 + (index % cols) as f32 * 34.0;
    let y = 8.0 + (index / cols) as f32 * 42.0;
    let inner_fill = Color(
        0.2 + ((index % 5) as f32) * 0.16,
        0.75 - ((index % 4) as f32) * 0.15,
        0.3 + ((index / 8) as f32) * 0.18,
        1.0,
    );
    let mut inner = shared_test_support::layer_node(
        rect(3.0, 3.0, 22.0, 24.0),
        ProjectiveTransform::identity(),
        GraphicsLayer {
            alpha: 0.85,
            ..GraphicsLayer::default()
        },
        vec![
            support::solid_rect(rect(0.0, 0.0, 22.0, 24.0), inner_fill),
            support::solid_rect(rect(5.0, 6.0, 12.0, 8.0), Color(0.95, 0.9, 0.2, 1.0)),
        ],
    );
    inner.node_id = Some(NodeId(3000 + index as usize));
    inner.cache_policy = CachePolicy::Offscreen;

    let mut outer = shared_test_support::layer_node(
        rect(0.0, 0.0, 28.0, 34.0),
        ProjectiveTransform::translation(x, y),
        GraphicsLayer {
            alpha: 0.9,
            ..GraphicsLayer::default()
        },
        vec![
            support::solid_rect(rect(0.0, 0.0, 28.0, 34.0), Color(0.18, 0.22, 0.30, 1.0)),
            RenderNode::Layer(Box::new(inner)),
            support::solid_rect(rect(4.0, 28.0, 20.0, 4.0), Color::WHITE),
        ],
    );
    outer.node_id = Some(NodeId(4000 + index as usize));
    outer.cache_policy = CachePolicy::Offscreen;
    RenderNode::Layer(Box::new(outer))
}

fn slice_rect(pixels: &[u8], width: u32, area: Rect) -> Vec<u8> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "test card rect coordinates are non-negative integers"
    )]
    let (x0, y0, w, h) = (
        area.x as u32,
        area.y as u32,
        area.width as u32,
        area.height as u32,
    );
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in y0..y0 + h {
        let start = ((y * width + x0) * 4) as usize;
        out.extend_from_slice(&pixels[start..start + (w * 4) as usize]);
    }
    out
}

fn empty_page_passes() -> u32 {
    let page = support::page_graph(
        WIDTH,
        HEIGHT,
        vec![support::solid_rect(
            rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
            Color::BLACK,
        )],
    );
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    support::capture_graph(&mut renderer, &page, WIDTH, HEIGHT);
    renderer
        .last_frame_stats()
        .expect("empty page stats")
        .pass_count
}

#[test]
fn many_offscreen_shader_layers_fill_in_shared_passes_with_same_picture() {
    const KEYS: u32 = 45;
    // Half of the 24 ms after which the budget takes a frame for a long one: its
    // interval spans two captures, so one of them took at least this.
    const CLEARLY_KEPT_PACE: Duration = Duration::from_millis(12);
    // Enough for one fill a frame, as on a host where each frame runs long.
    const FRAMES_TO_SETTLE: u32 = KEYS + 1;
    let _lock = support::gpu_test_lock();
    let baseline = empty_page_passes();

    let offscreen = offscreen_keys_graph(KEYS, CompositingStrategy::Offscreen);
    let reference = {
        let mut r = support::LockedRenderer::beside_locked().expect("reference renderer");
        support::capture_graph_settled(
            &mut r,
            &offscreen_keys_graph(KEYS, CompositingStrategy::Auto),
            WIDTH,
            HEIGHT,
        )
    };

    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let mut pass_counts = Vec::new();
    let mut settled_pixels = None;
    let mut slow_frames = 0;
    let mut captured_at = Instant::now();
    for _ in 0..FRAMES_TO_SETTLE {
        let frame = support::capture_graph(&mut renderer, &offscreen, WIDTH, HEIGHT);
        let before = std::mem::replace(&mut captured_at, Instant::now());
        slow_frames += u32::from(captured_at - before >= CLEARLY_KEPT_PACE);
        let stats = renderer.last_frame_stats().expect("frame statistics");
        pass_counts.push(stats.pass_count);
        settled_pixels = Some(frame.pixels);
        if stats.pipelines_settled() && !renderer.needs_frame_warmup() {
            break;
        }
    }
    let settled = settled_pixels.expect("at least one frame");
    let max_ramp_passes = baseline + 1;
    assert!(
        pass_counts.iter().all(|&passes| passes <= max_ramp_passes),
        "offscreen shader fills should share one pass per frame (<= {max_ramp_passes}, baseline={baseline}): {pass_counts:?}"
    );
    let extra_passes: u32 = pass_counts
        .iter()
        .map(|&p| p.saturating_sub(baseline))
        .sum();
    // A frame that ran long halves what the next one fills, so two more frames
    // make up for it.
    assert!(
        extra_passes < KEYS / 2 + 2 * slow_frames,
        "total extra fill passes across launch should scale logarithmically, not linearly with {KEYS}: extra={extra_passes}, slow frames={slow_frames}, per_frame={pass_counts:?}"
    );

    support::capture_graph(&mut renderer, &offscreen, WIDTH, HEIGHT);
    let steady = renderer.last_frame_stats().expect("steady stats");
    drop(renderer);
    assert!(
        steady.pass_count <= baseline,
        "settled frame should add 0 extra passes over baseline ({baseline}): {steady:?}"
    );
    assert_eq!(
        steady.layer_cache_hits, KEYS,
        "every offscreen shader should hit the cache at rest: {steady:?}"
    );
    support::assert_same_bytes(
        "45 batched offscreen shader layers match direct render",
        WIDTH,
        &settled,
        &reference.pixels,
    );
}

#[test]
fn many_foreground_shader_effect_layers_batch_content_and_effect_passes() {
    const CARDS: u32 = 36;
    let _lock = support::gpu_test_lock();
    let baseline = empty_page_passes();

    for (label, rotation_z, alpha, max_extra_passes, tolerance) in [
        ("grid-opaque", 0.0_f32, 1.0_f32, 1_u32, 1_u8),
        ("grid-alpha", 0.0_f32, 0.9_f32, 1_u32, 1_u8),
        ("rotated", 8.0_f32, 0.9_f32, 2_u32, 1_u8),
    ] {
        let batched_graph =
            foreground_shader_cards_graph(CARDS, rotation_z, alpha, BatchedMode::Batched);
        let standalone_graph =
            foreground_shader_cards_graph(CARDS, rotation_z, alpha, BatchedMode::Standalone);

        let mut batched_renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        let batched_frame =
            support::capture_graph(&mut batched_renderer, &batched_graph, WIDTH, HEIGHT);
        let first = batched_renderer
            .last_frame_stats()
            .expect("first frame stats");
        let max_passes = baseline + max_extra_passes;
        assert!(
            first.pass_count <= max_passes,
            "{label}: {CARDS} foreground shader layers should use <= {max_passes} passes (baseline={baseline} + {max_extra_passes}), got {} ({first:?})",
            first.pass_count
        );
        drop(batched_renderer);

        let mut ref_renderer = support::LockedRenderer::beside_locked().expect("reference GPU");
        let ref_frame = support::capture_graph(&mut ref_renderer, &standalone_graph, WIDTH, HEIGHT);
        drop(ref_renderer);

        support::assert_bytes_within(
            &format!("{label} batched foreground shader cards match standalone"),
            WIDTH,
            &batched_frame.pixels,
            &ref_frame.pixels,
            tolerance,
        );
    }
}

fn blur_cards_graph(bg: &RenderNode, count: u32, spec: BlurSpec) -> LayerNode {
    let mut nodes = Vec::with_capacity(count as usize + 1);
    nodes.push(bg.clone());
    for i in 0..count {
        nodes.push(blur_card(i, spec));
    }
    support::page_graph(WIDTH, HEIGHT, nodes)
}

fn assert_blur_cards_match_single(
    bg: &RenderNode,
    pixels: &[u8],
    samples: &[u32],
    spec: BlurSpec,
    tolerance: u8,
    label: &str,
) {
    let mut single_renderer = support::LockedRenderer::beside_locked().expect("reference GPU");
    let cols = 8_u32;
    for &sample in samples {
        let single = support::page_graph(WIDTH, HEIGHT, vec![bg.clone(), blur_card(sample, spec)]);
        let ref_frame = support::capture_graph(&mut single_renderer, &single, WIDTH, HEIGHT);
        let card_rect = rect(
            10.0 + (sample % cols) as f32 * 34.0,
            10.0 + (sample / cols) as f32 * 40.0,
            24.0,
            28.0,
        );
        let got = slice_rect(pixels, WIDTH, card_rect);
        let expected = slice_rect(&ref_frame.pixels, WIDTH, card_rect);
        support::assert_bytes_within(
            &format!("{label} card {sample} matches single-card unbatched render"),
            24,
            &got,
            &expected,
            tolerance,
        );
    }
    drop(single_renderer);
}

#[test]
fn many_foreground_blur_layers_batch_into_shared_passes_with_same_picture() {
    const CARDS: u32 = 32;
    let _lock = support::gpu_test_lock();
    let baseline = empty_page_passes();
    let bg = support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.04, 0.05, 0.07, 1.0),
    );

    for (label, radius, max_extra_passes, tolerance) in [
        ("small blur", 3.0_f32, 3_u32, 0_u8),
        ("large blur", 12.0_f32, 4_u32, 1_u8),
    ] {
        let spec = BlurSpec {
            radius,
            edge: TileMode::default(),
        };
        let graph = blur_cards_graph(&bg, CARDS, spec);
        let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        let frame = support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
        let first = renderer.last_frame_stats().expect("first blur frame stats");
        drop(renderer);
        let max_passes = baseline + max_extra_passes;
        assert!(
            first.pass_count <= max_passes,
            "{label}: {CARDS} blurred foreground layers should use <= {max_passes} passes (baseline={baseline} + {max_extra_passes}), got {} ({first:?})",
            first.pass_count
        );
        assert_blur_cards_match_single(
            &bg,
            &frame.pixels,
            &[0, 7, 15, 24, 31],
            spec,
            tolerance,
            label,
        );
    }
}

#[test]
fn cached_foreground_blur_sources_stay_batched_on_admission_and_edge_mode_change() {
    const CARDS: u32 = 16;
    let _lock = support::gpu_test_lock();
    let baseline = empty_page_passes();
    let max_passes = baseline + 3;
    let bg = support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.04, 0.05, 0.07, 1.0),
    );
    let initial_spec = BlurSpec {
        radius: 3.0,
        edge: TileMode::Clamp,
    };
    let updated_spec = BlurSpec {
        radius: 3.0,
        edge: TileMode::Decal,
    };
    let initial = blur_cards_graph(&bg, CARDS, initial_spec);
    let updated = blur_cards_graph(&bg, CARDS, updated_spec);

    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    for frame_idx in 0..=4 {
        support::capture_graph(&mut renderer, &initial, WIDTH, HEIGHT);
        let stats = renderer
            .last_frame_stats()
            .expect("warmup blur frame stats");
        assert!(
            stats.pass_count <= max_passes,
            "warmup frame {frame_idx} should stay within <= {max_passes} passes, got {} ({stats:?})",
            stats.pass_count
        );
    }
    let settled = renderer.last_frame_stats().expect("settled blur stats");
    assert!(
        settled.pass_count <= baseline && settled.layer_cache_hits >= CARDS,
        "settled blurred cards should draw from layer cache: {settled:?}"
    );

    let frame = support::capture_graph(&mut renderer, &updated, WIDTH, HEIGHT);
    let changed = renderer.last_frame_stats().expect("updated blur stats");
    drop(renderer);
    assert_eq!(
        changed.isolated_layer_renders, 0,
        "updated blur edge mode should skip re-rendering cached card sources: {changed:?}"
    );
    assert!(
        changed.layer_cache_hits >= CARDS,
        "updated blur edge mode should reuse cached card sources: {changed:?}"
    );
    assert!(
        changed.pass_count <= max_passes,
        "updated blur over {CARDS} cached sources should use <= {max_passes} passes, got {} ({changed:?})",
        changed.pass_count
    );
    assert_blur_cards_match_single(
        &bg,
        &frame.pixels,
        &[0, 5, 10, 15],
        updated_spec,
        1,
        "updated blur",
    );
}

#[test]
fn nested_isolated_foreground_layers_follow_dependency_levels_not_layer_count() {
    const CARDS: u32 = 32;
    let _lock = support::gpu_test_lock();
    let baseline = empty_page_passes();
    let bg = support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.05, 0.06, 0.08, 1.0),
    );
    let mut nodes = Vec::with_capacity(CARDS as usize + 1);
    nodes.push(bg.clone());
    for i in 0..CARDS {
        nodes.push(nested_card(i));
    }
    let graph = support::page_graph(WIDTH, HEIGHT, nodes);

    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let frame = support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
    let first = renderer
        .last_frame_stats()
        .expect("first nested frame stats");
    let max_passes = baseline + 2;
    assert!(
        first.pass_count <= max_passes,
        "64 isolated layers across 2 dependency levels should use <= {max_passes} passes (baseline={baseline} + 2), got {} ({first:?})",
        first.pass_count
    );

    // Copied-upload backends (such as Vulkan) use `AdmissionGate::copied_out_of_atlas`
    // (`patience = 2`), so they observe on frames 0-1, admit on frame 2, and hit
    // cache from frame 3; mapped-upload backends hit on frame 1. Every warmup
    // frame stays within the same 2-level pass bound.
    for frame_idx in 1..=2 {
        support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
        let warmup = renderer
            .last_frame_stats()
            .expect("warmup nested frame stats");
        assert!(
            warmup.pass_count <= max_passes,
            "warmup frame {frame_idx} should stay within <= {max_passes} passes (baseline={baseline} + 2), got {} ({warmup:?})",
            warmup.pass_count
        );
    }

    support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
    let steady = renderer.last_frame_stats().expect("steady nested stats");
    drop(renderer);
    assert!(
        steady.pass_count <= baseline,
        "settled frame with cached outer cards should add 0 extra passes over baseline ({baseline}): {steady:?}"
    );
    assert!(
        steady.layer_cache_hits >= CARDS,
        "outer cards should hit layer cache at rest: {steady:?}"
    );

    let mut single_renderer = support::LockedRenderer::beside_locked().expect("reference GPU");
    let expected_samples: Vec<(u32, Vec<u8>)> = [0_u32, 9, 18, 31]
        .into_iter()
        .map(|sample| {
            let single = support::page_graph(WIDTH, HEIGHT, vec![bg.clone(), nested_card(sample)]);
            let ref_frame = support::capture_graph(&mut single_renderer, &single, WIDTH, HEIGHT);
            let cols = 8_u32;
            let card_rect = rect(
                8.0 + (sample % cols) as f32 * 34.0,
                8.0 + (sample / cols) as f32 * 42.0,
                28.0,
                34.0,
            );
            (sample, slice_rect(&ref_frame.pixels, WIDTH, card_rect))
        })
        .collect();
    drop(single_renderer);
    for (sample, expected) in expected_samples {
        let cols = 8_u32;
        let card_rect = rect(
            8.0 + (sample % cols) as f32 * 34.0,
            8.0 + (sample / cols) as f32 * 42.0,
            28.0,
            34.0,
        );
        let got = slice_rect(&frame.pixels, WIDTH, card_rect);
        support::assert_bytes_within(
            &format!("nested card {sample} matches single-card render"),
            28,
            &got,
            &expected,
            1,
        );
    }
}

#[test]
fn single_cached_foreground_blur_takes_no_source_copy() {
    let _lock = support::gpu_test_lock();
    let bg = support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.04, 0.05, 0.07, 1.0),
    );
    let clamp = blur_cards_graph(
        &bg,
        1,
        BlurSpec {
            radius: 3.0,
            edge: TileMode::Clamp,
        },
    );
    let decal = blur_cards_graph(
        &bg,
        1,
        BlurSpec {
            radius: 3.0,
            edge: TileMode::Decal,
        },
    );
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    for _ in 0..4 {
        support::capture_graph(&mut renderer, &clamp, WIDTH, HEIGHT);
    }
    let frame = support::capture_graph(&mut renderer, &decal, WIDTH, HEIGHT);
    let stats = renderer.last_frame_stats().expect("frame stats");
    assert_eq!(
        stats.isolated_layer_renders, 0,
        "single blur card reuses its cached standalone source: {stats:?}"
    );
    assert!(
        stats.layer_cache_hits >= 1,
        "single blur card hits the layer cache: {stats:?}"
    );
    assert_eq!(
        stats.copy_count, 0,
        "a single standalone blur must not copy into a transient source atlas: {stats:?}"
    );
    drop(renderer);
    let mut reference = support::LockedRenderer::beside_locked().expect("reference GPU");
    let expected = support::capture_graph(&mut reference, &decal, WIDTH, HEIGHT);
    drop(reference);
    support::assert_bytes_within(
        "single cached blur after edge change",
        WIDTH,
        &frame.pixels,
        &expected.pixels,
        1,
    );
}

#[test]
fn foreground_blur_atlas_overflow_and_shrink_preserve_pixels() {
    let _lock = support::gpu_test_lock();
    let device = support::device::HeadlessDevice::request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        "blur-atlas-overflow-shrink-test",
    )
    .expect("GPU device");
    let mut renderer = WgpuRenderer::new(&[]);
    renderer.set_max_viewport_dims(Some([128, 128]));
    device.attach(
        &mut renderer,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        support::device::Pipelines::Inline,
    );

    let bg = support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.04, 0.05, 0.07, 1.0),
    );
    let overflow_spec = BlurSpec {
        radius: 3.0,
        edge: TileMode::default(),
    };
    let shrunk_spec = BlurSpec {
        radius: 4.5,
        edge: TileMode::default(),
    };
    let overflow_graph = blur_cards_graph(&bg, 32, overflow_spec);
    let shrunk_graph = blur_cards_graph(&bg, 4, shrunk_spec);

    let app_context = cranpose_ui::AppContext::new();
    renderer.scene_mut().describe(&overflow_graph);
    let overflow_frame = app_context
        .enter(|| renderer.capture_frame(WIDTH, HEIGHT))
        .expect("overflow frame");
    let overflow_stats = renderer.last_frame_stats().expect("overflow stats");
    renderer.scene_mut().describe(&shrunk_graph);
    let shrunk_frame = app_context
        .enter(|| renderer.capture_frame(WIDTH, HEIGHT))
        .expect("shrunk frame");
    let shrunk_stats = renderer.last_frame_stats().expect("shrunk stats");
    drop(renderer);

    assert!(
        overflow_stats.pass_count > shrunk_stats.pass_count,
        "32 blurred cards capped to a 128 px atlas must split across more passes than 4 cards (overflow={}, shrunk={})",
        overflow_stats.pass_count,
        shrunk_stats.pass_count
    );
    assert_blur_cards_match_single(
        &bg,
        &overflow_frame.pixels,
        &[0, 7, 15, 24, 31],
        overflow_spec,
        1,
        "overflow 128px atlas",
    );
    assert_blur_cards_match_single(
        &bg,
        &shrunk_frame.pixels,
        &[0, 1, 2, 3],
        shrunk_spec,
        1,
        "shrunk after overflow",
    );
    let mut fresh_shrunk = support::LockedRenderer::beside_locked().expect("reference GPU");
    let expected_shrunk = support::capture_graph(&mut fresh_shrunk, &shrunk_graph, WIDTH, HEIGHT);
    drop(fresh_shrunk);
    support::assert_bytes_within(
        "full shrunk frame after atlas overflow matches fresh renderer",
        WIDTH,
        &shrunk_frame.pixels,
        &expected_shrunk.pixels,
        1,
    );
}

fn sized_shader_layer(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    shader_index: u32,
    strategy: CompositingStrategy,
) -> RenderNode {
    let mut node = shared_test_support::layer_node(
        rect(0.0, 0.0, width, height),
        ProjectiveTransform::translation(x, y),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(key_shader(shader_index))),
            compositing_strategy: strategy,
            ..GraphicsLayer::default()
        },
        Vec::new(),
    );
    node.isolation.explicit_offscreen = strategy == CompositingStrategy::Offscreen;
    node.cache_policy = if node.isolation.explicit_offscreen {
        CachePolicy::Offscreen
    } else {
        CachePolicy::Auto
    };
    RenderNode::Layer(Box::new(node))
}

fn spare_shelf_blur_card(index: u32, alpha: f32, spec: BlurSpec) -> RenderNode {
    let cols = 5_u32;
    let x = 8.0 + (index % cols) as f32 * 52.0;
    let y = 8.0 + (index / cols) as f32 * 52.0;
    let fill = Color(
        0.2 + ((index % 5) as f32) * 0.16,
        0.35 + ((index % 3) as f32) * 0.2,
        0.75 - ((index % 4) as f32) * 0.12,
        alpha,
    );
    let mut card = shared_test_support::layer_node(
        rect(x, y, 44.0, 44.0),
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: Some(RenderEffect::blur_with_edge_treatment(
                spec.radius,
                spec.edge,
            )),
            ..GraphicsLayer::default()
        },
        vec![
            support::solid_rect(rect(2.0, 2.0, 40.0, 40.0), fill),
            support::solid_rect(rect(10.0, 10.0, 24.0, 24.0), Color(0.95, 0.95, 0.95, alpha)),
        ],
    );
    card.node_id = Some(NodeId(4000 + index as usize));
    card.cache_policy = CachePolicy::Offscreen;
    RenderNode::Layer(Box::new(card))
}

fn mixed_blur_and_shader_graph(
    blur_count: u32,
    blur_alpha: f32,
    shader_range: std::ops::Range<u32>,
    strategy: CompositingStrategy,
) -> LayerNode {
    let spec = BlurSpec {
        radius: 2.0,
        edge: TileMode::Clamp,
    };
    let shader_count = shader_range.len();
    let mut children = Vec::with_capacity(blur_count as usize + shader_count + 1);
    children.push(support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.05, 0.05, 0.08, 1.0),
    ));
    for i in 0..blur_count {
        children.push(spare_shelf_blur_card(i, blur_alpha, spec));
    }
    for (slot, shader_index) in shader_range.enumerate() {
        children.push(sized_shader_layer(
            10.0 + slot as f32 * 32.0,
            132.0,
            26.0,
            28.0,
            shader_index,
            strategy,
        ));
    }
    support::page_graph(WIDTH, HEIGHT, children)
}

fn capture_until_warm(
    renderer: &mut support::LockedRenderer,
    graph: &LayerNode,
    max_pass_count: Option<u32>,
    label: &str,
) -> cranpose_render_wgpu::CapturedFrame {
    let mut frame = None;
    for _ in 0..16 {
        let captured = support::capture_graph(renderer, graph, WIDTH, HEIGHT);
        let stats = renderer.last_frame_stats().expect("frame stats");
        if let Some(limit) = max_pass_count {
            assert!(
                stats.pass_count <= limit,
                "{label} (got {}, blur_only={limit})",
                stats.pass_count
            );
        }
        frame = Some(captured);
        if stats.pipelines_settled() && !renderer.needs_frame_warmup() {
            break;
        }
    }
    assert!(
        !renderer.needs_frame_warmup(),
        "{label}: warm-up did not finish within 16 frames"
    );
    frame.expect("at least one frame")
}

#[test]
fn offscreen_shader_layers_share_surface_atlas_pass_with_sibling_surfaces() {
    // Ten 44x44 blurred cards (56x56 padded) pack 3 per shelf across 4 shelves,
    // leaving 112x56 spare on the final shelf so 1 or 4 26x28 fills fold without
    // repacking or growing the atlas. Translucent fills keep the pass depth-off.
    const BLURS: u32 = 10;
    const ALPHA: f32 = 0.65;
    let _lock = support::gpu_test_lock();
    let warm_blur_card = support::page_graph(
        WIDTH,
        HEIGHT,
        vec![spare_shelf_blur_card(
            99,
            ALPHA,
            BlurSpec {
                radius: 2.0,
                edge: TileMode::Clamp,
            },
        )],
    );
    let empty = mixed_blur_and_shader_graph(0, ALPHA, 0..0, CompositingStrategy::Auto);
    let mut blur_only_renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    support::capture_graph_settled(&mut blur_only_renderer, &warm_blur_card, WIDTH, HEIGHT);
    support::capture_graph(&mut blur_only_renderer, &empty, WIDTH, HEIGHT);
    let blur_only = mixed_blur_and_shader_graph(BLURS, ALPHA, 0..0, CompositingStrategy::Offscreen);
    support::capture_graph(&mut blur_only_renderer, &blur_only, WIDTH, HEIGHT);
    let blur_only_passes = blur_only_renderer
        .last_frame_stats()
        .expect("blur-only stats")
        .pass_count;
    support::capture_graph(&mut blur_only_renderer, &blur_only, WIDTH, HEIGHT);
    let blur_only_hits = blur_only_renderer
        .last_frame_stats()
        .expect("blur-only cached stats")
        .layer_cache_hits;
    drop(blur_only_renderer);

    // Separate offscreen shaders open the adaptive per-frame pixel budget so
    // the measured frame admits all `shader_count` target fills at once.
    let warm_budget = mixed_blur_and_shader_graph(0, ALPHA, 10..18, CompositingStrategy::Offscreen);
    for shader_count in [1_u32, 4] {
        let warm_shaders =
            mixed_blur_and_shader_graph(0, ALPHA, 0..shader_count, CompositingStrategy::Auto);
        let reference_graph =
            mixed_blur_and_shader_graph(BLURS, ALPHA, 0..shader_count, CompositingStrategy::Auto);
        let mut ref_renderer = support::LockedRenderer::beside_locked().expect("reference GPU");
        let reference =
            support::capture_graph_settled(&mut ref_renderer, &reference_graph, WIDTH, HEIGHT);
        drop(ref_renderer);

        let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        support::capture_graph_settled(&mut renderer, &warm_blur_card, WIDTH, HEIGHT);
        support::capture_graph_settled(&mut renderer, &warm_budget, WIDTH, HEIGHT);
        capture_until_warm(&mut renderer, &warm_budget, None, "warm fill budget");
        support::capture_graph_settled(&mut renderer, &warm_shaders, WIDTH, HEIGHT);

        let mixed = mixed_blur_and_shader_graph(
            BLURS,
            ALPHA,
            0..shader_count,
            CompositingStrategy::Offscreen,
        );
        // Under CI load the adaptive fill pace (24 ms) can split the four fills
        // across frames; keep enforcing the shared pass cap until every fill lands.
        let label =
            format!("shader_count={shader_count} should share spare depth-off surface atlas space");
        let frame = capture_until_warm(&mut renderer, &mixed, Some(blur_only_passes), &label);

        support::capture_graph(&mut renderer, &mixed, WIDTH, HEIGHT);
        let cached = renderer.last_frame_stats().expect("cached stats");
        drop(renderer);
        assert!(
            cached.layer_cache_hits >= blur_only_hits + shader_count,
            "shader_count={shader_count} folded fills should populate the layer cache above blur_only ({blur_only_hits}): {cached:?}"
        );
        support::assert_same_bytes(
            "folded offscreen shader fills match direct render",
            WIDTH,
            &frame.pixels,
            &reference.pixels,
        );
    }
}

fn transient_translucent_layer(
    id: usize,
    bounds: Rect,
    effect: Option<RenderEffect>,
) -> RenderNode {
    let mut node = shared_test_support::layer_node(
        bounds,
        ProjectiveTransform::identity(),
        GraphicsLayer {
            alpha: 0.7,
            render_effect: effect,
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        },
        vec![support::solid_rect(
            rect(0.0, 0.0, bounds.width, bounds.height),
            Color(0.25, 0.45, 0.75, 0.5),
        )],
    );
    node.node_id = Some(NodeId(id));
    node.isolation.explicit_offscreen = true;
    node.cache_policy = CachePolicy::Offscreen;
    RenderNode::Layer(Box::new(node))
}

fn repack_layout_graph(with_shader: bool, blur: BlurSpec) -> LayerNode {
    let blur_effect = || {
        Some(RenderEffect::blur_with_edge_treatment(
            blur.radius,
            blur.edge,
        ))
    };
    let mut children = vec![
        transient_translucent_layer(5001, rect(8.0, 8.0, 4080.0, 1984.0), blur_effect()),
        transient_translucent_layer(5002, rect(8.0, 8.0, 4080.0, 1584.0), blur_effect()),
        transient_translucent_layer(5003, rect(0.0, 0.0, 4096.0, 1400.0), None),
    ];
    if with_shader {
        children.push(sized_shader_layer(
            0.0,
            0.0,
            32.0,
            1800.0,
            0,
            CompositingStrategy::Offscreen,
        ));
    }
    support::page_graph(4096, 2048, children)
}

#[test]
fn shader_fill_does_not_repack_transient_blur_group_across_atlases() {
    const VW: u32 = 4096;
    const VH: u32 = 2048;
    let _lock = support::gpu_test_lock();
    let blur = BlurSpec {
        radius: 2.0,
        edge: TileMode::Clamp,
    };
    let warm_blur = support::page_graph(
        64,
        64,
        vec![transient_translucent_layer(
            5099,
            rect(8.0, 8.0, 24.0, 24.0),
            Some(RenderEffect::blur_with_edge_treatment(
                blur.radius,
                blur.edge,
            )),
        )],
    );
    let warm_budget = support::page_graph(
        64,
        1808,
        vec![sized_shader_layer(
            0.0,
            0.0,
            32.0,
            1800.0,
            11,
            CompositingStrategy::Offscreen,
        )],
    );
    let warm_shader = support::page_graph(
        64,
        64,
        vec![sized_shader_layer(
            0.0,
            0.0,
            32.0,
            32.0,
            0,
            CompositingStrategy::Auto,
        )],
    );

    let mut base_renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    support::capture_graph_settled(&mut base_renderer, &warm_blur, 64, 64);
    support::capture_graph(
        &mut base_renderer,
        &repack_layout_graph(false, blur),
        VW,
        VH,
    );
    let base_stats = base_renderer.last_frame_stats().expect("base stats");
    drop(base_renderer);

    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    support::capture_graph_settled(&mut renderer, &warm_blur, 64, 64);
    support::capture_graph_settled(&mut renderer, &warm_budget, 64, 1808);
    support::capture_graph_settled(&mut renderer, &warm_shader, 64, 64);
    support::capture_graph(&mut renderer, &repack_layout_graph(true, blur), VW, VH);
    let mixed_stats = renderer.last_frame_stats().expect("mixed stats");
    drop(renderer);

    assert_eq!(
        mixed_stats.blur_passes, base_stats.blur_passes,
        "shader fill must not split the two blurred surfaces across atlases: mixed={mixed_stats:?}, base={base_stats:?}"
    );
    assert!(
        mixed_stats.pass_count <= base_stats.pass_count + 1,
        "shader fill must not add passes by repacking atlases (got {}, base={})",
        mixed_stats.pass_count,
        base_stats.pass_count
    );
}

#[test]
fn shader_fill_does_not_disable_depth_on_opaque_surface_atlas_pass() {
    const BLURS: u32 = 10;
    const ALPHA: f32 = 1.0;
    let _lock = support::gpu_test_lock();
    let warm_blur_card = support::page_graph(
        WIDTH,
        HEIGHT,
        vec![spare_shelf_blur_card(
            98,
            ALPHA,
            BlurSpec {
                radius: 2.0,
                edge: TileMode::Clamp,
            },
        )],
    );
    let empty = mixed_blur_and_shader_graph(0, ALPHA, 0..0, CompositingStrategy::Auto);
    let base_graph =
        mixed_blur_and_shader_graph(BLURS, ALPHA, 0..0, CompositingStrategy::Offscreen);
    let mut base_renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    support::capture_graph_settled(&mut base_renderer, &warm_blur_card, WIDTH, HEIGHT);
    support::capture_graph(&mut base_renderer, &empty, WIDTH, HEIGHT);
    support::capture_graph(&mut base_renderer, &base_graph, WIDTH, HEIGHT);
    let base_stats = base_renderer.last_frame_stats().expect("base stats");
    drop(base_renderer);
    assert!(
        base_stats.depth_passes > 0,
        "opaque surface atlas test expects at least one depth-on pass: {base_stats:?}"
    );

    let warm_budget = mixed_blur_and_shader_graph(0, ALPHA, 10..18, CompositingStrategy::Offscreen);
    let warm_shader = mixed_blur_and_shader_graph(0, ALPHA, 0..1, CompositingStrategy::Auto);
    let mixed_graph =
        mixed_blur_and_shader_graph(BLURS, ALPHA, 0..1, CompositingStrategy::Offscreen);
    let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    support::capture_graph_settled(&mut renderer, &warm_blur_card, WIDTH, HEIGHT);
    support::capture_graph_settled(&mut renderer, &warm_budget, WIDTH, HEIGHT);
    support::capture_graph_settled(&mut renderer, &warm_shader, WIDTH, HEIGHT);
    let frame = support::capture_graph(&mut renderer, &mixed_graph, WIDTH, HEIGHT);
    let mixed_stats = renderer.last_frame_stats().expect("mixed stats");
    drop(renderer);

    assert_eq!(
        mixed_stats.depth_passes, base_stats.depth_passes,
        "folding a shader fill must not turn depth off on an opaque surface atlas pass: mixed={mixed_stats:?}, base={base_stats:?}"
    );

    let reference_graph =
        mixed_blur_and_shader_graph(BLURS, ALPHA, 0..1, CompositingStrategy::Auto);
    let mut ref_renderer = support::LockedRenderer::beside_locked().expect("reference GPU");
    let reference =
        support::capture_graph_settled(&mut ref_renderer, &reference_graph, WIDTH, HEIGHT);
    drop(ref_renderer);
    support::assert_same_bytes(
        "depth-preserving shader fill beside opaque surfaces matches direct render",
        WIDTH,
        &frame.pixels,
        &reference.pixels,
    );
}
