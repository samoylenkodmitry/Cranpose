//! While pipelines compile on the background compiler, frames draw without
//! waiting for them: shapes as fallback triangles, and what has no fallback
//! left out. The renderer asks for frames until the pipelines land, and the
//! frame drawn then shows what a renderer that builds every pipeline where
//! it is first needed shows, though earlier frames kept layers drawn before.

use cranpose_core::NodeId;
use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, DrawRunNode, LayerNode, PrimitivePhase, ProjectiveTransform, RenderNode},
    layer_transform::layer_transform_to_parent,
};
use cranpose_ui_graphics::{
    Color, DrawScope, DrawScopeDefault, GraphicsLayer, Point, RUNTIME_SHADER_PRELUDE_WGSL, Rect,
    RenderEffect, RuntimeShader, ShaderPlaceholder, Size,
};

use crate::{
    shared_test_support,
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

/// A page with a label, and a tilted, translucent card holding a swatch and
/// a label of its own: the card draws in a pass of its own, which the page's
/// pass then composites.
fn page_with_tilted_card() -> LayerNode {
    page_with_tilted_card_and(Vec::new())
}

/// [`page_with_tilted_card`] with `more` drawn over it.
fn page_with_tilted_card_and(more: Vec<RenderNode>) -> LayerNode {
    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let mut card = shared_test_support::layer_node(
        rect(70.0, 20.0, 80.0, 60.0),
        ProjectiveTransform::identity(),
        GraphicsLayer {
            alpha: 0.7,
            rotation_z: 12.0,
            ..GraphicsLayer::default()
        },
        vec![
            support::solid_rect(rect(0.0, 0.0, 80.0, 60.0), Color(0.2, 0.4, 0.9, 1.0)),
            support::solid_rect(rect(8.0, 8.0, 24.0, 24.0), Color(0.9, 0.8, 0.1, 1.0)),
            support::text_node(9, "Card", rect(8.0, 36.0, 64.0, 20.0), 14.0),
        ],
    );
    // a node whose layer the cache may keep
    card.node_id = Some(NodeId(1));
    card.cache_policy = CachePolicy::Auto;
    let mut nodes: Vec<RenderNode> = vec![
        support::solid_rect(frame, Color::BLACK),
        support::solid_rect(rect(6.0, 6.0, 50.0, 50.0), Color(0.9, 0.2, 0.2, 1.0)),
        support::text_node(7, "Page", rect(6.0, 62.0, 60.0, 24.0), 16.0),
        RenderNode::Layer(Box::new(card)),
    ];
    nodes.extend(more);
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        nodes,
    )
}

/// A pane drawn by a shader no other test draws, red while it compiles.
pub(crate) fn shader_pane() -> RenderNode {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // a pane beside a kept card {}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(0.0, 0.0, 1.0, 1.0);
         }}",
        std::process::id()
    ));
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color(1.0, 0.0, 0.0, 1.0),
        shape: None,
    }));
    shader.set_position_independent(true);
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        rect(0.0, 0.0, 24.0, 16.0),
        ProjectiveTransform::translation(8.0, 70.0),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            ..GraphicsLayer::default()
        },
        Vec::new(),
    )))
}

/// Solid, gradient and stroked shapes, each kind with a pipeline of its own.
fn shapes() -> RenderNode {
    let mut recording = cranpose_ui_graphics::CommandRecording::default();
    let mut scope = DrawScopeDefault::new(Size::new(WIDTH as f32, HEIGHT as f32), &mut recording);
    support::record_mixed_scene(&mut scope);
    RenderNode::DrawRun(DrawRunNode::new(
        PrimitivePhase::BeforeChildren,
        scope.into_primitives(),
    ))
}

/// The shapes on the page, and again in a layer at half opacity turned by
/// `degrees` about its centre: projected from its target while turned,
/// blitted one to one at zero.
fn turned(degrees: f32) -> LayerNode {
    let bounds = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let turn = GraphicsLayer {
        alpha: 0.5,
        rotation_z: degrees,
        ..GraphicsLayer::default()
    };
    let layer = shared_test_support::layer_node(
        bounds,
        layer_transform_to_parent(
            bounds,
            Point::new(WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0),
            &turn,
        ),
        turn,
        vec![shapes()],
    );
    support::page_graph(
        WIDTH,
        HEIGHT,
        vec![shapes(), RenderNode::Layer(Box::new(layer))],
    )
}

/// What a renderer that builds each pipeline where it is first needed draws
/// for `graph`, after `before`.
fn built_where_needed(before: Option<&LayerNode>, graph: &LayerNode) -> Vec<u8> {
    let mut reference = LockedRenderer::beside_locked().expect("reference renderer");
    if let Some(before) = before {
        support::capture_graph(&mut reference, before, WIDTH, HEIGHT);
    }
    support::capture_graph(&mut reference, graph, WIDTH, HEIGHT).pixels
}

/// What a synchronous renderer draws for `graph` after deferred offscreen
/// fills have settled.
fn built_where_needed_settled(before: Option<&LayerNode>, graph: &LayerNode) -> Vec<u8> {
    let mut reference = LockedRenderer::beside_locked().expect("reference renderer");
    if let Some(before) = before {
        support::capture_graph_settled(&mut reference, before, WIDTH, HEIGHT);
    }
    support::capture_graph_settled(&mut reference, graph, WIDTH, HEIGHT).pixels
}

/// Draws `before`, if any, and then `graph` until its pipelines landed,
/// asserting the first frame found them still compiling and asked for the
/// frames after it; the frame once they landed.
fn landed(before: Option<&LayerNode>, graph: &LayerNode) -> Vec<u8> {
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    let first = before.unwrap_or(graph);
    let hold = cranpose_render_wgpu::CompileHoldGuard::install();
    support::capture_graph(&mut renderer, first, WIDTH, HEIGHT);
    drop(hold);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    assert!(
        !stats.pipelines_settled(),
        "the first frame draws while its pipelines compile: {stats:?}"
    );
    assert!(
        renderer.needs_frame_warmup(),
        "a frame drawn without its pipelines asks for the frames after it"
    );
    support::capture_graph_settled(&mut renderer, graph, WIDTH, HEIGHT).pixels
}

#[test]
fn a_layer_kept_while_its_pipelines_compiled_is_drawn_again_once_they_land() {
    let graph = page_with_tilted_card();
    let frame = landed(None, &graph);
    assert!(
        support::distinct_colors(&frame) > 4,
        "the page, its label and the card show"
    );
    support::assert_same_bytes(
        "the frame once the pipelines landed",
        WIDTH,
        &frame,
        &built_where_needed(None, &graph),
    );
}

#[test]
fn a_layer_turned_back_onto_the_pixel_grid_while_its_blit_compiled_draws_it_once_it_lands() {
    let (turned, back) = (turned(12.0), turned(0.0));
    support::assert_same_bytes(
        "the layer back on the grid once its blit landed",
        WIDTH,
        &landed(Some(&turned), &back),
        &built_where_needed(Some(&turned), &back),
    );
}

#[test]
fn a_kept_layer_drawn_with_its_own_pipelines_stays_kept_when_another_pipeline_lands() {
    let (card, beside) = (
        page_with_tilted_card(),
        page_with_tilted_card_and(vec![shader_pane()]),
    );
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    support::capture_graph_settled(&mut renderer, &card, WIDTH, HEIGHT);
    for _ in 0..3 {
        support::capture_graph(&mut renderer, &card, WIDTH, HEIGHT);
    }
    let kept = renderer.last_frame_stats().expect("frame statistics");
    assert!(kept.layer_cache_hits > 0, "the card is kept: {kept:?}");
    support::capture_graph(&mut renderer, &beside, WIDTH, HEIGHT);
    let waiting = renderer.last_frame_stats().expect("frame statistics");
    assert_eq!(
        waiting.placeholder_draws, 1,
        "the pane waits for its shader"
    );
    support::wait_for_background_compiler_idle();
    let landed = support::capture_graph(&mut renderer, &beside, WIDTH, HEIGHT);
    let stats = renderer.last_frame_stats().expect("frame statistics");
    drop(renderer);
    assert_eq!(stats.placeholder_draws, 0, "the pane's shader landed");
    assert!(
        stats.layer_cache_hits > 0,
        "the card holds no stand-in, so the landing keeps it: {stats:?}"
    );
    support::assert_same_bytes(
        "the frame once the pane's shader landed",
        WIDTH,
        &landed.pixels,
        &built_where_needed(Some(&card), &beside),
    );
}

/// A unique offscreen runtime shader pane at `(x, y)` tinted by `index`.
fn unique_offscreen_shader_pane(tag: &str, index: usize, x: f32, y: f32) -> RenderNode {
    let green = (index % 8) as f32 / 8.0;
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // compile-span shader {tag} #{index} pid={}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(0.15, {green:.4}, 0.85, 1.0);
         }}",
        std::process::id()
    ));
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color(0.8, 0.2, 0.2, 1.0),
        shape: None,
    }));
    shader.set_position_independent(true);
    let mut node = shared_test_support::layer_node(
        rect(0.0, 0.0, 14.0, 14.0),
        ProjectiveTransform::translation(x, y),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            ..GraphicsLayer::default()
        },
        Vec::new(),
    );
    node.node_id = Some(NodeId(100 + index));
    node.cache_policy = CachePolicy::Offscreen;
    RenderNode::Layer(Box::new(node))
}

/// Captures frames until all pipelines settle, returning the final pixels and
/// the cache misses observed on each frame.
fn capture_compile_span(renderer: &mut LockedRenderer, graph: &LayerNode) -> (Vec<u8>, Vec<u32>) {
    let mut misses_per_frame = Vec::new();
    let frame = support::settle(|| {
        let frame = support::capture_graph(renderer, graph, WIDTH, HEIGHT);
        let stats = renderer.last_frame_stats().expect("frame statistics");
        misses_per_frame.push(stats.layer_cache_misses);
        (stats, frame)
    });
    assert!(
        !renderer.awaits_pipelines(),
        "settled frame should not still await compiling pipelines"
    );
    (frame.pixels, misses_per_frame)
}

#[test]
fn compile_span_keeps_ready_layers_and_bounds_pending_layers_to_two_fills() {
    const CARDS: u32 = 4;
    const SHADERS: u32 = 8;

    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let mut nodes: Vec<RenderNode> = vec![support::solid_rect(frame, Color::BLACK)];
    for i in 0..CARDS {
        let mut card = shared_test_support::layer_node(
            rect(4.0 + i as f32 * 38.0, 6.0, 34.0, 36.0),
            ProjectiveTransform::identity(),
            GraphicsLayer {
                alpha: 0.85,
                rotation_z: 8.0,
                ..GraphicsLayer::default()
            },
            vec![
                support::solid_rect(rect(0.0, 0.0, 34.0, 36.0), Color(0.2, 0.35, 0.8, 1.0)),
                support::text_node(
                    10 + i as usize,
                    &format!("K{i}"),
                    rect(4.0, 10.0, 26.0, 16.0),
                    12.0,
                ),
            ],
        );
        card.node_id = Some(NodeId(1 + i as usize));
        card.cache_policy = CachePolicy::Offscreen;
        nodes.push(RenderNode::Layer(Box::new(card)));
    }
    for i in 0..SHADERS {
        let x = 4.0 + (i as f32) * 18.0;
        nodes.push(unique_offscreen_shader_pane("bound", i as usize, x, 56.0));
    }
    let graph = shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        nodes,
    );

    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    let (pixels, mut misses_per_frame) = capture_compile_span(&mut renderer, &graph);
    // When atomic swap-in finishes the compile span in fewer frames than
    // `copied_out_of_atlas` admission patience (2 frames after first sight),
    // advance through admission before asserting settled cache hits.
    for _ in misses_per_frame.len()..3 {
        support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
        let stats = renderer.last_frame_stats().expect("admission statistics");
        misses_per_frame.push(stats.layer_cache_misses);
    }
    let total_misses: u32 = misses_per_frame.iter().sum();

    // Each card fills at most twice (interim + final) and each offscreen shader
    // fills at most once once its pipeline lands.
    let max_expected_misses = CARDS * 2 + SHADERS;
    assert!(
        total_misses <= max_expected_misses,
        "layers refilled repeatedly across compile span: total_misses={total_misses} > {max_expected_misses}, per_frame={misses_per_frame:?}"
    );

    support::capture_graph(&mut renderer, &graph, WIDTH, HEIGHT);
    let settled = renderer.last_frame_stats().expect("settled statistics");
    drop(renderer);
    assert_eq!(
        settled.layer_cache_misses, 0,
        "settled frame should hit every kept layer: {settled:?}"
    );
    assert!(
        settled.layer_cache_hits >= CARDS + SHADERS,
        "settled frame should keep all cards and shaders: {settled:?}"
    );
    support::assert_same_bytes(
        "compile-span settled frame matches synchronous render",
        WIDTH,
        &pixels,
        &built_where_needed_settled(None, &graph),
    );
}

fn offscreen_solid_cell(id: usize, x: f32, color: Color) -> RenderNode {
    let mut cell = shared_test_support::layer_node(
        rect(x, 6.0, 20.0, 20.0),
        ProjectiveTransform::identity(),
        GraphicsLayer {
            alpha: 0.9,
            ..GraphicsLayer::default()
        },
        vec![support::solid_rect(rect(0.0, 0.0, 20.0, 20.0), color)],
    );
    cell.node_id = Some(NodeId(id));
    cell.cache_policy = CachePolicy::Offscreen;
    RenderNode::Layer(Box::new(cell))
}

#[test]
fn flat_atlas_keeps_ready_members_when_sibling_pipeline_lands() {
    const READY_CELLS: u32 = 4;
    const TEXT_CELLS: u32 = 2;
    const SHADERS: u32 = 6;

    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    // Warm the flat-atlas solid-rect pipeline (two offscreen solid cells) so
    // `READY_CELLS` draw with ready pipelines on frame 0 of the full scene
    // while glyphs and runtime shaders compile.
    let mut warmup_nodes: Vec<RenderNode> = vec![support::solid_rect(frame, Color::BLACK)];
    for i in 0..2u32 {
        warmup_nodes.push(offscreen_solid_cell(
            190 + i as usize,
            4.0 + i as f32 * 24.0,
            Color(0.5, 0.5, 0.5, 1.0),
        ));
    }
    let warmup = shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        warmup_nodes,
    );

    let mut nodes: Vec<RenderNode> = vec![support::solid_rect(frame, Color::BLACK)];
    for i in 0..READY_CELLS {
        nodes.push(offscreen_solid_cell(
            200 + i as usize,
            4.0 + i as f32 * 24.0,
            Color(0.2 + i as f32 * 0.15, 0.7, 0.3, 1.0),
        ));
    }
    for i in 0..TEXT_CELLS {
        let mut cell = shared_test_support::layer_node(
            rect(104.0 + i as f32 * 26.0, 6.0, 22.0, 20.0),
            ProjectiveTransform::identity(),
            GraphicsLayer {
                alpha: 0.9,
                ..GraphicsLayer::default()
            },
            vec![
                support::solid_rect(rect(0.0, 0.0, 22.0, 20.0), Color(0.3, 0.3, 0.7, 1.0)),
                support::text_node(
                    300 + i as usize,
                    &format!("T{i}"),
                    rect(2.0, 2.0, 18.0, 16.0),
                    12.0,
                ),
            ],
        );
        cell.node_id = Some(NodeId(220 + i as usize));
        cell.cache_policy = CachePolicy::Offscreen;
        nodes.push(RenderNode::Layer(Box::new(cell)));
    }
    for i in 0..SHADERS {
        nodes.push(unique_offscreen_shader_pane(
            "atlas",
            i as usize,
            4.0 + i as f32 * 22.0,
            44.0,
        ));
    }
    let graph = shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        nodes,
    );

    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    support::capture_graph_settled(&mut renderer, &warmup, WIDTH, HEIGHT);

    let (pixels, misses_per_frame) = capture_compile_span(&mut renderer, &graph);
    let total_misses: u32 = misses_per_frame.iter().sum();

    // Ready solid cells fill once (never evicted when sibling glyph or shader
    // pipelines land), text cells fill at most twice, and offscreen shaders
    // fill once when ready.
    let max_expected_misses = READY_CELLS + TEXT_CELLS * 2 + SHADERS;
    assert!(
        total_misses <= max_expected_misses,
        "ready flat atlas members refilled when sibling pipelines landed: total_misses={total_misses} > {max_expected_misses}, per_frame={misses_per_frame:?}"
    );

    drop(renderer);
    support::assert_same_bytes(
        "flat atlas compile-span frame matches synchronous render",
        WIDTH,
        &pixels,
        &built_where_needed_settled(Some(&warmup), &graph),
    );
}

fn browser_effect_cards_graph(blur_edge: cranpose_ui_graphics::TileMode) -> LayerNode {
    let frame = Rect::from_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // sampled card parity {}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let atlas_size = vec2<f32>(textureDimensions(input_texture));
             let rect = u[59u];
             let has_rect = rect.z > 0.0 && rect.w > 0.0;
             let safe_size = max(rect.zw, vec2<f32>(1.0));
             let inset = vec2<f32>(0.5) / safe_size;
             let mapped = (rect.xy + clamp(input.uv, inset, vec2<f32>(1.0) - inset) * rect.zw) / atlas_size;
             let src = textureSampleLevel(input_texture, input_sampler, select(input.uv, mapped, has_rect), 0.0);
             let rgb = clamp(src.rgb * 0.8 + vec3<f32>(0.05), vec3<f32>(0.0), vec3<f32>(1.0));
             return vec4<f32>(rgb, src.a) * u[63u].z;
         }}",
        std::process::id()
    ));
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color(0.24, 0.29, 0.38, 1.0),
        shape: None,
    }));
    shader.set_position_independent(true);
    shader.set_batched_source(true);
    let mut nodes = vec![support::solid_rect(frame, Color(0.07, 0.09, 0.12, 1.0))];
    for i in 0..4usize {
        let x = 6.0 + i as f32 * 38.0;
        let fill = Color(0.25 + i as f32 * 0.16, 0.42, 0.72 - i as f32 * 0.1, 1.0);
        let mut sampled = shared_test_support::layer_node(
            rect(0.0, 0.0, 32.0, 34.0),
            ProjectiveTransform::translation(x, 8.0),
            GraphicsLayer {
                render_effect: Some(RenderEffect::runtime_shader(shader.clone())),
                ..GraphicsLayer::default()
            },
            vec![
                support::solid_rect(rect(0.0, 0.0, 32.0, 34.0), fill),
                support::text_node(300 + i, &format!("S{i}"), rect(4.0, 8.0, 24.0, 16.0), 10.0),
            ],
        );
        sampled.node_id = Some(NodeId(310 + i));
        sampled.cache_policy = CachePolicy::Offscreen;
        nodes.push(RenderNode::Layer(Box::new(sampled)));

        let blur_fill = Color(0.22, 0.68 - i as f32 * 0.12, 0.36 + i as f32 * 0.14, 1.0);
        let mut blurred = shared_test_support::layer_node(
            rect(0.0, 0.0, 32.0, 34.0),
            ProjectiveTransform::translation(x, 52.0),
            GraphicsLayer {
                render_effect: Some(RenderEffect::blur_with_edge_treatment(3.0, blur_edge)),
                ..GraphicsLayer::default()
            },
            vec![
                support::solid_rect(rect(0.0, 0.0, 32.0, 34.0), blur_fill),
                support::solid_rect(rect(10.0, 11.0, 12.0, 12.0), Color(0.96, 0.88, 0.46, 1.0)),
            ],
        );
        blurred.node_id = Some(NodeId(320 + i));
        blurred.cache_policy = CachePolicy::Offscreen;
        nodes.push(RenderNode::Layer(Box::new(blurred)));
    }
    shared_test_support::layer_node(
        frame,
        ProjectiveTransform::identity(),
        GraphicsLayer::default(),
        nodes,
    )
}

#[test]
fn browser_effect_cards_match_reference_after_delayed_compile_and_cache_reuse() {
    use cranpose_ui_graphics::TileMode;
    let clamp_graph = browser_effect_cards_graph(TileMode::Clamp);
    let decal_graph = browser_effect_cards_graph(TileMode::Decal);

    let mut renderer = support::browser_renderer_compiling_in_background().expect("GPU required");
    support::capture_graph(&mut renderer, &clamp_graph, WIDTH, HEIGHT);
    let first_stats = renderer.last_frame_stats().expect("first frame stats");
    assert!(
        !first_stats.pipelines_settled(),
        "browser-mode renderer starts while pipelines compile: {first_stats:?}"
    );
    let settled = support::capture_graph_settled(&mut renderer, &clamp_graph, WIDTH, HEIGHT);
    renderer.compile_pipelines_in_background();
    let mut cached = support::capture_graph_settled(&mut renderer, &clamp_graph, WIDTH, HEIGHT);
    for _ in 0..3 {
        cached = support::capture_graph(&mut renderer, &clamp_graph, WIDTH, HEIGHT);
    }
    let cached_stats = renderer.last_frame_stats().expect("cached frame stats");
    assert!(
        cached_stats.layer_cache_hits > 0 && cached_stats.isolated_layer_renders == 0,
        "effect cards reuse retained cache entries after compile settles: {cached_stats:?}"
    );
    let decal = support::capture_graph_settled(&mut renderer, &decal_graph, WIDTH, HEIGHT);
    let decal_stats = renderer.last_frame_stats().expect("decal frame stats");
    assert!(
        decal_stats.isolated_layer_renders == 0 && decal_stats.layer_cache_hits >= 4,
        "blur edge change reuses cached standalone sources without re-rendering cards: {decal_stats:?}"
    );
    let clamp_again = support::capture_graph_settled(&mut renderer, &clamp_graph, WIDTH, HEIGHT);
    drop(renderer);

    let ref_clamp = built_where_needed_settled(None, &clamp_graph);
    let ref_decal = built_where_needed_settled(None, &decal_graph);
    support::assert_same_bytes(
        "settled browser effect cards",
        WIDTH,
        &settled.pixels,
        &ref_clamp,
    );
    support::assert_same_bytes(
        "cached browser effect cards",
        WIDTH,
        &cached.pixels,
        &ref_clamp,
    );
    support::assert_same_bytes(
        "decal blur over cached sources",
        WIDTH,
        &decal.pixels,
        &ref_decal,
    );
    support::assert_same_bytes(
        "repeated clamp blur reuse",
        WIDTH,
        &clamp_again.pixels,
        &ref_clamp,
    );
}

// A pane of an app shader no other test draws, `name` in its source, at the
// left of row `y`: it shows red until its pipeline lands.
fn unique_shader_pane(name: &str, y: f32) -> RenderNode {
    let mut shader = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // {name} {}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(0.0, 0.5, 1.0, 1.0);
         }}",
        std::process::id()
    ));
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color(1.0, 0.0, 0.0, 1.0),
        shape: None,
    }));
    shader.set_position_independent(true);
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        rect(0.0, 0.0, 24.0, 16.0),
        ProjectiveTransform::translation(8.0, y),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            ..GraphicsLayer::default()
        },
        Vec::new(),
    )))
}

#[test]
fn a_final_frame_clears_a_superseded_placeholder_landing_so_shows_scene_settles() {
    let _lock = support::gpu_test_lock();
    let mut renderer =
        LockedRenderer::beside_locked_compiling_in_background().expect("GPU required");
    let device = renderer.try_device().expect("device").clone();
    let (texture, view) = support::swapchain_target(&device, WIDTH, HEIGHT);
    let plain = support::page_graph(
        WIDTH,
        HEIGHT,
        vec![support::solid_rect(
            rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
            Color(0.1, 0.3, 0.5, 1.0),
        )],
    );
    renderer.scene_mut().describe(&plain);
    support::draw_settled(&mut renderer, |r| {
        r.render_swapchain_image_for_tests(&texture, &view, 0, 2, false)
    })
    .expect("prime swapchain image");
    support::wait_for_background_compiler_idle();

    let hold = cranpose_render_wgpu::CompileHoldGuard::install();
    let with_shader = support::page_graph(
        WIDTH,
        HEIGHT,
        vec![
            support::solid_rect(rect(0.0, 0.0, WIDTH as f32, HEIGHT as f32), Color::BLACK),
            unique_shader_pane("superseded placeholder shader", 70.0),
        ],
    );
    renderer.scene_mut().describe(&with_shader);
    support::draw_settled(&mut renderer, |r| {
        r.render_swapchain_image_for_tests(&texture, &view, 0, 2, false)
    })
    .expect("draw shader placeholder frame");
    assert!(
        renderer.awaits_pipelines(),
        "placeholder frame waits on the held shader compile"
    );

    // Next frame replaces the scene with final pixels while the obsolete shader is still compiling.
    renderer.scene_mut().describe(&plain);
    support::draw_settled(&mut renderer, |r| {
        r.render_swapchain_image_for_tests(&texture, &view, 1, 2, false)
    })
    .expect("draw superseding final frame");
    assert!(
        !renderer.awaits_pipelines(),
        "final frame does not await pipelines"
    );

    drop(hold);
    support::wait_for_background_compiler_idle();

    let shows_scene = renderer.shows_scene(WIDTH, HEIGHT);
    let needs_warmup = renderer.needs_frame_warmup();
    drop(renderer);
    assert!(shows_scene, "surface already shows the final plain scene");
    assert!(
        !needs_warmup,
        "an obsolete compile landing after a superseding final frame must not keep warmup active"
    );
}

#[test]
fn shows_scene_does_not_skip_a_due_deferred_fill() {
    use std::{
        num::NonZeroU32,
        time::{Duration, Instant},
    };

    let _lock = support::gpu_test_lock();
    let mut renderer = LockedRenderer::beside_locked().expect("GPU required");
    let device = renderer.try_device().expect("device").clone();
    let (width, height) = (96, 16);
    let (texture, view) = support::swapchain_target(&device, width, height);
    renderer.set_fresh_fill_limit(Some(cranpose_render_wgpu::FreshFillLimit {
        fills: NonZeroU32::new(1).expect("one fill"),
        span: Duration::from_millis(2),
        idle_bytes: 0,
    }));
    let page = support::page_graph(
        width,
        height,
        crate::offscreen_shader_layers::distinct_offscreen_shader_cells(2, 16),
    );
    renderer.scene_mut().describe(&page);
    support::draw_settled(&mut renderer, |r| {
        r.render_swapchain_image_for_tests(&texture, &view, 0, 2, false)
    })
    .expect("draw first throttled frame");

    let deadline = Instant::now() + Duration::from_millis(100);
    while renderer
        .frame_warmup_due_in()
        .is_some_and(|due| !due.is_zero())
        && Instant::now() < deadline
    {
        #[expect(
            clippy::disallowed_methods,
            reason = "wait for deferred fill pacing deadline in integration test"
        )]
        std::thread::sleep(Duration::from_millis(1));
    }
    let needs_warmup = renderer.needs_frame_warmup();
    let shows_scene = renderer.shows_scene(width, height);
    drop(renderer);
    assert!(needs_warmup, "deferred fill must become due for warmup");
    assert!(
        !shows_scene,
        "a surface with a due deferred fill must render instead of claiming it shows the scene"
    );
}

#[test]
fn a_scene_held_for_its_pipelines_keeps_its_layers_and_shadows() {
    let _lock = support::gpu_test_lock();
    let mut renderer =
        LockedRenderer::beside_locked_compiling_in_background().expect("GPU required");
    let device = renderer.try_device().expect("device").clone();
    let (texture, view) = support::swapchain_target(&device, WIDTH, HEIGHT);
    // The limit of a host short of memory: a kept layer goes after a few
    // frames that do not read it.
    renderer.set_fresh_fill_limit(Some(cranpose_render_wgpu::FreshFillLimit {
        fills: std::num::NonZeroU32::new(16).expect("sixteen fills"),
        span: std::time::Duration::from_millis(1),
        idle_bytes: 0,
    }));
    let draw = |renderer: &mut LockedRenderer, image_kept: bool| {
        support::draw_settled(renderer, |r| {
            r.render_swapchain_image_for_tests(&texture, &view, 0, 1, image_kept)
        })
        .expect("draw frame");
        renderer.last_frame_stats().expect("frame stats")
    };
    let mut kept = crate::offscreen_shader_layers::distinct_offscreen_shader_cells(4, 16);
    kept.push(support::drop_shadow(
        rect(60.0, 40.0, 40.0, 24.0),
        Color::BLACK,
        8.0,
    ));
    let page = support::page_graph(WIDTH, HEIGHT, kept.clone());
    renderer.scene_mut().describe(&page);
    let _first = draw(&mut renderer, false);
    support::wait_for_background_compiler_idle();
    let filled = draw(&mut renderer, false);
    assert_eq!(filled.effect_applies, 4, "the page fills its layers");
    assert!(filled.blur_passes > 0, "the page blurs its shadow");
    // The four fills count for the limit's span. A pane described within it has
    // its compile put off, and the held frame that starts the compile draws.
    support::wait_for_background_compiler_idle();

    let hold = cranpose_render_wgpu::CompileHoldGuard::install();
    let mut children = kept;
    children.push(unique_shader_pane("shader of a held scene", 70.0));
    renderer
        .scene_mut()
        .describe(&support::page_graph(WIDTH, HEIGHT, children));
    let _placeholder = draw(&mut renderer, true);
    // More frames than any host keeps an unread layer or shadow for.
    for _ in 0..130 {
        let held = draw(&mut renderer, true);
        assert_eq!(held.pass_count, 0, "a held frame draws nothing: {held:?}");
    }
    assert!(renderer.awaits_pipelines(), "the shader still compiles");
    drop(hold);
    support::wait_for_background_compiler_idle();

    let landed = draw(&mut renderer, false);
    drop(renderer);
    assert!(landed.pass_count > 0, "the pane's shader lands: {landed:?}");
    assert_eq!(
        (
            landed.layer_cache_hits,
            landed.layer_cache_misses,
            landed.blur_passes
        ),
        (4, 0, 0),
        "the page's layers and shadow stay kept: {landed:?}"
    );
}
