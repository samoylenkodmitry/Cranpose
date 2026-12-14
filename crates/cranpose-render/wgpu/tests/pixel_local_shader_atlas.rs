// Verifies independent pixel-local shaders collapse into parent-pass draws or
// the shared shader atlas while neighbor-sampling shaders preserve isolation
// barriers and sampling margins without cross-slot bleed.

use cranpose_core::NodeId;
use cranpose_render_common::{
    graph::{CachePolicy, ProjectiveTransform, RenderNode},
    layer_transform::layer_transform_to_parent,
};
use cranpose_ui_graphics::{
    Color, CompositingStrategy, CutDirection, GradientCutMaskSpec, GradientFadeMaskSpec,
    GraphicsLayer, LIQUID_TAB_LIGHTING_WGSL, LIQUID_VIBRANCY_WGSL, LayerShape, Point,
    RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RoundedCornerShape, RuntimeShader,
    ShaderPlaceholder, gradient_cut_mask_effect, gradient_fade_dst_out_effect,
    rounded_alpha_mask_effect,
};

use crate::{shared_test_support, support};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 200;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn empty_page_passes() -> u32 {
    let page = support::page_graph(
        WIDTH,
        HEIGHT,
        vec![support::solid_rect(
            rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
            Color(0.05, 0.06, 0.08, 1.0),
        )],
    );
    let mut renderer = support::headless_renderer().expect("GPU required");
    support::capture_graph(&mut renderer, &page, WIDTH, HEIGHT);
    renderer
        .last_frame_stats()
        .expect("empty page stats")
        .pass_count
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

fn card_color(index: u32) -> Color {
    match index % 4 {
        0 => Color(0.92, 0.16, 0.14, 1.0),
        1 => Color(0.14, 0.88, 0.22, 1.0),
        2 => Color(0.16, 0.34, 0.94, 1.0),
        _ => Color(0.92, 0.78, 0.12, 1.0),
    }
}

fn builtin_pixel_local_card(index: u32) -> RenderNode {
    let cols = 6_u32;
    let x = 8.0 + (index % cols) as f32 * 50.0;
    let y = 8.0 + (index / cols) as f32 * 44.0;
    let bounds = rect(0.0, 0.0, 40.0, 34.0);
    let effect = match index % 3 {
        0 => gradient_cut_mask_effect(
            &GradientCutMaskSpec {
                progress: 0.72,
                feather: 6.0,
                corner_radius: 6.0,
                direction: CutDirection::LeftToRight,
            },
            bounds.width,
            bounds.height,
        ),
        1 => rounded_alpha_mask_effect(bounds.width, bounds.height, 8.0, 2.0),
        _ => gradient_fade_dst_out_effect(
            &GradientFadeMaskSpec {
                start: 2.0,
                end: 26.0,
                direction: CutDirection::TopToBottom,
            },
            bounds.width,
            bounds.height,
        ),
    };
    let mut node = shared_test_support::layer_node(
        bounds,
        ProjectiveTransform::translation(x, y),
        GraphicsLayer {
            alpha: 0.85,
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(6.0)),
            render_effect: Some(effect),
            ..GraphicsLayer::default()
        },
        vec![
            support::solid_rect(bounds, card_color(index)),
            support::solid_rect(rect(6.0, 6.0, 18.0, 12.0), Color::WHITE),
        ],
    );
    node.node_id = Some(NodeId(9000 + index as usize));
    RenderNode::Layer(Box::new(node))
}

fn unbatched_procedural_shader(index: u32) -> RuntimeShader {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // transient shader-only test pid={}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let edge = min(min(input.uv.x, 1.0 - input.uv.x), min(input.uv.y, 1.0 - input.uv.y));
             let rim = select(0.25, 0.92, edge > 0.14);
             return vec4<f32>(u[0u].x * rim, u[0u].y * rim, 0.72 * rim, 1.0);
         }}",
        std::process::id()
    ));
    shader.set_float4(
        0,
        ((index % 6) as f32 + 1.0) / 7.0,
        ((index / 6) as f32 + 1.0) / 5.0,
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

fn unbatched_neighbor_shader(index: u32) -> RuntimeShader {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // unbatched neighbor-sampling shader pid={}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let dims = max(vec2<f32>(textureDimensions(input_texture)), vec2<f32>(1.0));
             let step = vec2<f32>(6.0, 6.0) / dims;
             let c = textureSampleLevel(input_texture, input_sampler, input.uv, 0.0);
             let l = textureSampleLevel(input_texture, input_sampler, clamp(input.uv - vec2<f32>(step.x, 0.0), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
             let r = textureSampleLevel(input_texture, input_sampler, clamp(input.uv + vec2<f32>(step.x, 0.0), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
             let u_tap = textureSampleLevel(input_texture, input_sampler, clamp(input.uv - vec2<f32>(0.0, step.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
             let d_tap = textureSampleLevel(input_texture, input_sampler, clamp(input.uv + vec2<f32>(0.0, step.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
             let avg = (c + l + r + u_tap + d_tap) * 0.2;
             return vec4<f32>(avg.rgb * u[0u].x, avg.a);
         }}",
        std::process::id()
    ));
    shader.set_float(0, 0.85 + ((index % 3) as f32) * 0.05);
    shader.set_input_padding(6.0);
    shader.set_position_independent(true);
    shader
}

fn neighbor_foreground_card(index: u32) -> RenderNode {
    let cols = 4_u32;
    let x = 14.0 + (index % cols) as f32 * 74.0;
    let y = 12.0 + (index / cols) as f32 * 44.0;
    let bounds = rect(0.0, 0.0, 52.0, 28.0);
    let mut node = shared_test_support::layer_node(
        bounds,
        ProjectiveTransform::translation(x, y),
        GraphicsLayer {
            alpha: 0.85,
            render_effect: Some(RenderEffect::runtime_shader(unbatched_neighbor_shader(
                index,
            ))),
            ..GraphicsLayer::default()
        },
        vec![
            support::solid_rect(bounds, card_color(index)),
            support::solid_rect(rect(16.0, 6.0, 20.0, 14.0), Color::WHITE),
        ],
    );
    node.node_id = Some(NodeId(9200 + index as usize));
    RenderNode::Layer(Box::new(node))
}

fn transient_shader_only_card(
    index: u32,
    scale: f32,
    rotation_z: f32,
    strategy: CompositingStrategy,
) -> RenderNode {
    let cols = 6_u32;
    let x = 10.0 + (index % cols) as f32 * 50.0;
    let y = 10.0 + (index / cols) as f32 * 44.0;
    let bounds = rect(0.0, 0.0, 36.0, 30.0);
    let layer = GraphicsLayer {
        alpha: 0.78,
        scale,
        rotation_z,
        clip: true,
        shape: LayerShape::Rounded(RoundedCornerShape::uniform(6.0)),
        render_effect: Some(RenderEffect::runtime_shader(unbatched_procedural_shader(
            index,
        ))),
        compositing_strategy: strategy,
        ..GraphicsLayer::default()
    };
    let transform = layer_transform_to_parent(bounds, Point::new(x, y), &layer);
    let mut node = shared_test_support::layer_node(bounds, transform, layer, Vec::new());
    node.isolation.explicit_offscreen = strategy == CompositingStrategy::Offscreen;
    node.cache_policy = if node.isolation.explicit_offscreen {
        CachePolicy::Offscreen
    } else {
        CachePolicy::Auto
    };
    RenderNode::Layer(Box::new(node))
}

#[test]
fn builtin_pixel_local_shaders_batch_surface_and_draw_in_parent_pass() {
    const CARDS: u32 = 18;
    let baseline = empty_page_passes();
    let bg = support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.05, 0.06, 0.08, 1.0),
    );
    let mut children = Vec::with_capacity(CARDS as usize + 1);
    children.push(bg.clone());
    for i in 0..CARDS {
        children.push(builtin_pixel_local_card(i));
    }
    let graph = support::page_graph(WIDTH, HEIGHT, children);

    let mut renderer = support::headless_renderer().expect("GPU required");
    let frame = support::capture_graph_settled(&mut renderer, &graph, WIDTH, HEIGHT);
    let stats = renderer.last_frame_stats().expect("batched frame stats");
    drop(renderer);

    let max_passes = baseline + 1;
    assert!(
        stats.pass_count <= max_passes,
        "{CARDS} built-in pixel-local mask cards with alpha+rounded_clip should share 1 surface atlas + parent-pass draws (<= {max_passes}, baseline={baseline}), got {} ({stats:?})",
        stats.pass_count
    );

    let mut single_renderer = support::headless_renderer().expect("reference GPU");
    for sample in [0_u32, 1, 2, 11, 17] {
        let single = support::page_graph(
            WIDTH,
            HEIGHT,
            vec![bg.clone(), builtin_pixel_local_card(sample)],
        );
        let expected = support::capture_graph_settled(&mut single_renderer, &single, WIDTH, HEIGHT);
        let cols = 6_u32;
        let area = rect(
            8.0 + (sample % cols) as f32 * 50.0,
            8.0 + (sample / cols) as f32 * 44.0,
            40.0,
            34.0,
        );
        support::assert_bytes_within(
            &format!("built-in pixel-local card {sample} matches single-card render"),
            40,
            &slice_rect(&frame.pixels, WIDTH, area),
            &slice_rect(&expected.pixels, WIDTH, area),
            1,
        );
    }
    drop(single_renderer);
}

#[test]
fn transient_and_clipped_shader_only_layers_share_shader_atlas_pass() {
    const CARDS: u32 = 18;
    let baseline = empty_page_passes();
    let bg = support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.05, 0.06, 0.08, 1.0),
    );

    for (label, scale, rotation_z, strategy) in [
        (
            "transient-grid-clipped-alpha",
            1.0_f32,
            0.0_f32,
            CompositingStrategy::Auto,
        ),
        (
            "transient-scaled-clipped-alpha",
            0.75_f32,
            0.0_f32,
            CompositingStrategy::Auto,
        ),
        (
            "transient-rotated-clipped-alpha",
            1.0_f32,
            8.0_f32,
            CompositingStrategy::Auto,
        ),
        (
            "offscreen-clipped-alpha",
            1.0_f32,
            0.0_f32,
            CompositingStrategy::Offscreen,
        ),
    ] {
        let mut children = Vec::with_capacity(CARDS as usize + 1);
        children.push(bg.clone());
        for i in 0..CARDS {
            children.push(transient_shader_only_card(i, scale, rotation_z, strategy));
        }
        let graph = support::page_graph(WIDTH, HEIGHT, children);

        let mut renderer = support::headless_renderer().expect("GPU required");
        let frame = support::capture_graph_settled(&mut renderer, &graph, WIDTH, HEIGHT);
        let stats = renderer.last_frame_stats().expect("shader-only stats");
        drop(renderer);

        let max_passes = baseline + 1;
        assert!(
            stats.pass_count <= max_passes,
            "{label}: {CARDS} unbatched shader-only layers should share 1 shader atlas pass (<= {max_passes}, baseline={baseline}), got {} ({stats:?})",
            stats.pass_count
        );

        let mut single_renderer = support::headless_renderer().expect("reference GPU");
        for sample in [0_u32, 7, 17] {
            let single = support::page_graph(
                WIDTH,
                HEIGHT,
                vec![
                    bg.clone(),
                    transient_shader_only_card(sample, scale, rotation_z, strategy),
                ],
            );
            let expected =
                support::capture_graph_settled(&mut single_renderer, &single, WIDTH, HEIGHT);
            let cols = 6_u32;
            let area = rect(
                6.0 + (sample % cols) as f32 * 50.0,
                6.0 + (sample / cols) as f32 * 44.0,
                44.0,
                38.0,
            );
            support::assert_bytes_within(
                &format!("{label} card {sample} matches single-card render"),
                44,
                &slice_rect(&frame.pixels, WIDTH, area),
                &slice_rect(&expected.pixels, WIDTH, area),
                1,
            );
        }
        drop(single_renderer);
    }
}

#[test]
fn unbatched_neighbor_sampling_foreground_shaders_share_output_atlas_without_bleed() {
    const CARDS: u32 = 16;
    let baseline = empty_page_passes();
    let bg = support::solid_rect(
        rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        Color(0.04, 0.05, 0.07, 1.0),
    );
    let mut children = Vec::with_capacity(CARDS as usize + 1);
    children.push(bg.clone());
    for i in 0..CARDS {
        children.push(neighbor_foreground_card(i));
    }
    let graph = support::page_graph(WIDTH, HEIGHT, children);

    let mut renderer = support::headless_renderer().expect("GPU required");
    let frame = support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
    let stats = renderer
        .last_frame_stats()
        .expect("neighbor foreground stats");
    drop(renderer);

    // Each card renders its own standalone surface (preserving sampling edges)
    // while all 16 shader executions collapse into 1 shared shader atlas pass
    // (total <= baseline + CARDS + 1 instead of baseline + 2 * CARDS).
    let max_passes = baseline + CARDS + 1;
    assert!(
        stats.pass_count <= max_passes,
        "{CARDS} unbatched neighbor-sampling foreground cards should collapse shader passes into 1 shared atlas pass (<= {max_passes}, baseline={baseline}), got {} ({stats:?})",
        stats.pass_count
    );

    let mut single_renderer = support::headless_renderer().expect("reference GPU");
    for sample in [0_u32, 1, 6, 15] {
        let single = support::page_graph(
            WIDTH,
            HEIGHT,
            vec![bg.clone(), neighbor_foreground_card(sample)],
        );
        let expected = support::capture_graph(&mut single_renderer, &single, WIDTH, HEIGHT);
        let cols = 4_u32;
        let area = rect(
            14.0 + (sample % cols) as f32 * 74.0,
            12.0 + (sample / cols) as f32 * 44.0,
            52.0,
            28.0,
        );
        support::assert_bytes_within(
            &format!("unbatched neighbor foreground card {sample} has zero cross-slot bleed"),
            52,
            &slice_rect(&frame.pixels, WIDTH, area),
            &slice_rect(&expected.pixels, WIDTH, area),
            1,
        );
    }
    drop(single_renderer);
}

fn rounded_backdrop_node(area: Rect, radius: f32, shader: RuntimeShader) -> RenderNode {
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        area,
        ProjectiveTransform::identity(),
        GraphicsLayer {
            clip: true,
            shape: LayerShape::Rounded(RoundedCornerShape::uniform(radius)),
            backdrop_effect: Some(RenderEffect::runtime_shader(shader)),
            ..GraphicsLayer::default()
        },
        Vec::new(),
    )))
}

fn neighbor_backdrop_node(area: Rect, index: u32) -> RenderNode {
    rounded_backdrop_node(area, 8.0, unbatched_neighbor_shader(index))
}

#[test]
fn unbatched_neighbor_sampling_backdrop_shaders_share_atlas_and_preserve_barriers() {
    const BACKDROPS: u32 = 12;
    let baseline = empty_page_passes();
    let bg_nodes = vec![
        support::solid_rect(
            rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
            Color(0.08, 0.10, 0.14, 1.0),
        ),
        support::solid_rect(rect(0.0, 0.0, 160.0, 200.0), Color(0.85, 0.22, 0.18, 1.0)),
        support::solid_rect(rect(160.0, 0.0, 160.0, 200.0), Color(0.18, 0.72, 0.88, 1.0)),
    ];
    let slot_rect = |i: u32| {
        rect(
            12.0 + (i % 4) as f32 * 76.0,
            12.0 + (i / 4) as f32 * 60.0,
            56.0,
            42.0,
        )
    };
    let mut children = bg_nodes.clone();
    for i in 0..BACKDROPS {
        children.push(neighbor_backdrop_node(slot_rect(i), i));
    }
    let graph = support::page_graph(WIDTH, HEIGHT, children);

    let mut renderer = support::headless_renderer().expect("GPU required");
    let frame = support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
    let stats = renderer.last_frame_stats().expect("backdrop atlas stats");
    drop(renderer);

    // 12 isolated backdrop texture copies (preserving sampling margins) + 1 stage
    // flush + 1 shared Backdrop Shader Atlas Pass (<= baseline + 2 instead of
    // baseline + 1 + BACKDROPS).
    let max_passes = baseline + 2;
    assert!(
        stats.pass_count <= max_passes,
        "{BACKDROPS} sibling unbatched backdrop shaders should collapse into 1 shared shader atlas pass (<= {max_passes}, baseline={baseline}), got {} ({stats:?})",
        stats.pass_count
    );

    let mut single_renderer = support::headless_renderer().expect("reference GPU");
    for sample in [0_u32, 3, 8, 11] {
        let area = slot_rect(sample);
        let mut single_children = bg_nodes.clone();
        single_children.push(neighbor_backdrop_node(area, sample));
        let single = support::page_graph(WIDTH, HEIGHT, single_children);
        let expected = support::capture_graph(&mut single_renderer, &single, WIDTH, HEIGHT);
        support::assert_bytes_within(
            &format!("unbatched neighbor backdrop {sample} matches standalone capture"),
            56,
            &slice_rect(&frame.pixels, WIDTH, area),
            &slice_rect(&expected.pixels, WIDTH, area),
            1,
        );
    }
    drop(single_renderer);

    // An overlapping backdrop over backdrop 0 must split into a second stage so
    // it reads the first backdrop's composited pixels (barrier preserved).
    let overlay = neighbor_backdrop_node(slot_rect(0), 99);
    let mut layered_children = bg_nodes.clone();
    for i in 0..BACKDROPS {
        layered_children.push(neighbor_backdrop_node(slot_rect(i), i));
    }
    layered_children.push(overlay.clone());
    let layered_graph = support::page_graph(WIDTH, HEIGHT, layered_children);
    let mut layered_renderer = support::headless_renderer().expect("GPU required");
    let layered_frame =
        support::capture_graph(&mut layered_renderer, &layered_graph, WIDTH, HEIGHT);
    let layered_stats = layered_renderer
        .last_frame_stats()
        .expect("layered backdrop stats");
    drop(layered_renderer);
    assert!(
        layered_stats.stages >= 2,
        "overlapping backdrop must split into >= 2 stages to preserve read barrier: {layered_stats:?}"
    );
    let mut pair_nodes = bg_nodes;
    pair_nodes.push(neighbor_backdrop_node(slot_rect(0), 0));
    pair_nodes.push(overlay);
    let pair_graph = support::page_graph(WIDTH, HEIGHT, pair_nodes);
    let mut pair_renderer = support::headless_renderer().expect("reference GPU");
    let expected_overlay = support::capture_graph(&mut pair_renderer, &pair_graph, WIDTH, HEIGHT);
    drop(pair_renderer);
    support::assert_bytes_within(
        "overlapping unbatched backdrop reads composited stage-0 result",
        56,
        &slice_rect(&layered_frame.pixels, WIDTH, slot_rect(0)),
        &slice_rect(&expected_overlay.pixels, WIDTH, slot_rect(0)),
        1,
    );
}

#[test]
fn liquid_tab_lighting_and_vibrancy_batch_in_shared_backdrop_atlas_at_nonzero_slot() {
    let baseline = empty_page_passes();
    let bg = vec![
        support::solid_rect(rect(0.0, 0.0, 160.0, 200.0), Color(0.88, 0.28, 0.22, 1.0)),
        support::solid_rect(rect(160.0, 0.0, 160.0, 200.0), Color(0.18, 0.36, 0.86, 1.0)),
    ];
    let left_rect = rect(16.0, 24.0, 120.0, 56.0);
    let right_rect = rect(180.0, 24.0, 120.0, 56.0);

    let make_tab_lighting = |bounds: Rect| -> RenderNode {
        let mut shader = RuntimeShader::new(LIQUID_TAB_LIGHTING_WGSL);
        shader.set_position_independent(true);
        shader.set_batched_source(true);
        shader.set_float4(0, bounds.width, bounds.height, 45.0, 28.0);
        shader.set_float4(4, 0.6, 0.25, 46.5, 0.0);
        rounded_backdrop_node(bounds, 10.0, shader)
    };

    let make_vibrancy = |bounds: Rect| -> RenderNode {
        let mut shader = RuntimeShader::new(LIQUID_VIBRANCY_WGSL);
        shader.set_position_independent(true);
        shader.set_batched_source(true);
        shader.set_float4(0, 0.9, bounds.width, bounds.height, 1.0);
        shader.set_float4(4, 60.0, 28.0, 44.0, 28.0);
        shader.set_float4(8, 0.2, 0.6, 1.0, 1.0);
        shader.set_float(12, 1.0);
        rounded_backdrop_node(bounds, 10.0, shader)
    };

    let mut both = bg.clone();
    both.push(make_tab_lighting(left_rect));
    both.push(make_vibrancy(right_rect));
    let graph = support::page_graph(WIDTH, HEIGHT, both);

    let mut renderer = support::headless_renderer().expect("GPU required");
    let frame = support::capture_graph_settled(&mut renderer, &graph, WIDTH, HEIGHT);
    let stats = renderer
        .last_frame_stats()
        .expect("shared liquid backdrop stats");
    drop(renderer);

    assert_eq!(
        stats.stages, 1,
        "TabLighting + Vibrancy must share 1 backdrop stage: {stats:?}"
    );
    assert!(
        stats.offscreen_acquires <= 1,
        "TabLighting + Vibrancy must share at most 1 backdrop capture atlas (got {}): {stats:?}",
        stats.offscreen_acquires
    );
    assert!(
        stats.pass_count <= baseline + 2,
        "TabLighting + Vibrancy should share 1 stage flush + 1 backdrop capture atlas pass (<= {}, baseline={baseline}), got {} ({stats:?})",
        baseline + 2,
        stats.pass_count
    );

    let mut single_renderer = support::headless_renderer().expect("reference GPU");
    for (label, node, area) in [
        ("tab lighting", make_tab_lighting(left_rect), left_rect),
        (
            "vibrancy at nonzero atlas slot",
            make_vibrancy(right_rect),
            right_rect,
        ),
    ] {
        let mut single_nodes = bg.clone();
        single_nodes.push(node);
        let single = support::page_graph(WIDTH, HEIGHT, single_nodes);
        let expected = support::capture_graph_settled(&mut single_renderer, &single, WIDTH, HEIGHT);
        support::assert_bytes_within(
            &format!("{label} matches standalone render"),
            120,
            &slice_rect(&frame.pixels, WIDTH, area),
            &slice_rect(&expected.pixels, WIDTH, area),
            1,
        );
    }
    drop(single_renderer);
}
