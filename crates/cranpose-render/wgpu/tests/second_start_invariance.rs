use std::{fs, path::Path, time::Duration};

use cranpose_liquid::{
    Glass, GlassDynamics, GlassFaceTone, GlassTintAmount, LiquidColors, LiquidShape,
};
use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{
    CompileHoldGuard, pipelines_created, shader_stages_folded, spirv_cache_hits,
};
use cranpose_ui_graphics::{
    BlendMode, Brush, Color, CompositingStrategy, CornerRadii, DrawPrimitive, GraphicsLayer,
    LayerShape, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RoundedCornerShape, RuntimeShader,
    ShaderPlaceholder, ShadowPrimitive, Size, Stroke,
};

use crate::{
    pipeline_cache_lifecycle::CacheFiles,
    shared_test_support,
    support::{self, glass_page::GlassFolds},
};

pub(crate) const WIDTH: u32 = 340;
pub(crate) const HEIGHT: u32 = 280;

fn sampled_app_shader_variant(tag: usize) -> RuntimeShader {
    let green = 0.65 + (tag % 6) as f32 * 0.05;
    let source = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
// second-start-invariance-app-shader-v{tag}
@fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
    let atlas_size = vec2<f32>(textureDimensions(input_texture));
    let rect = u[59u];
    let has_rect = rect.z > 0.0 && rect.w > 0.0;
    let safe_size = max(rect.zw, vec2<f32>(1.0));
    let inset = vec2<f32>(0.5) / safe_size;
    let mapped = (rect.xy + clamp(input.uv, inset, vec2<f32>(1.0) - inset) * rect.zw) / atlas_size;
    let src = textureSampleLevel(input_texture, input_sampler, select(input.uv, mapped, has_rect), 0.0);
    return vec4<f32>(clamp(src.rgb * vec3<f32>(0.82, {green:.4}, 0.76) + vec3<f32>(0.05), vec3<f32>(0.0), vec3<f32>(1.0)), src.a);
}}"
    );
    let mut shader = RuntimeShader::new(&source);
    shader.set_placeholder(Some(ShaderPlaceholder {
        color: Color::from_rgb_u8(54, 62, 82),
        shape: None,
    }));
    shader.set_position_independent(true);
    shader.set_batched_source(true);
    shader
}

fn offscreen_card(
    origin: (f32, f32),
    size: (f32, f32),
    render_effect: Option<RenderEffect>,
    children: impl FnOnce(Rect) -> Vec<RenderNode>,
) -> RenderNode {
    let bounds = Rect::from_size(Size::new(size.0, size.1));
    let mut layer = shared_test_support::layer_node(
        bounds,
        ProjectiveTransform::translation(origin.0, origin.1),
        GraphicsLayer {
            render_effect,
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        },
        children(bounds),
    );
    layer.isolation.explicit_offscreen = true;
    layer.cache_policy = CachePolicy::Offscreen;
    RenderNode::Layer(Box::new(layer))
}

fn offscreen_effect_card(
    origin: (f32, f32),
    size: (f32, f32),
    effect: RenderEffect,
    bg: Color,
    label: &str,
) -> RenderNode {
    offscreen_card(origin, size, Some(effect), |bounds| {
        vec![
            support::solid_rect(bounds, bg),
            support::text_node(
                10,
                label,
                Rect {
                    x: 4.0,
                    y: 4.0,
                    width: size.0 - 8.0,
                    height: size.1 - 8.0,
                },
                12.0,
            ),
        ]
    })
}

fn large_flat_glass() -> Glass {
    Glass::regular()
        .shape(LiquidShape::RoundedRect(12.0))
        .no_clip()
        .shadow(false)
        .face_lighting(false)
        .face_tone(GlassFaceTone {
            black: 0.08,
            white: 0.94,
            saturation: 1.0,
            max_luminance: 1.0,
        })
        .blur_radius(0.0)
        .pane_blur_radius(0.0)
        .adaptive_frost(Color::WHITE, 0.0)
        .edge_refraction(4.0)
        .highlight(0.0)
}

fn glass_node(glass: &Glass) -> RenderNode {
    let colors = LiquidColors::dark(Color::from_rgb_u8(120, 140, 255));
    let effect = glass.backdrop_effect(&colors, 1.0, GlassDynamics::default());
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        Rect::from_size(Size::new(300.0, 190.0)),
        ProjectiveTransform::translation(20.0, 76.0),
        GraphicsLayer {
            backdrop_effect: Some(effect),
            ..GraphicsLayer::default()
        },
        Vec::new(),
    )))
}

fn multi_pipeline_scene() -> LayerNode {
    let mut children = support::striped_page(WIDTH, HEIGHT);
    children.push(support::draw_node(
        DrawPrimitive::RoundRect {
            rect: Rect {
                x: 8.0,
                y: 8.0,
                width: 48.0,
                height: 48.0,
            },
            brush: Brush::solid(Color(0.2, 0.6, 0.9, 1.0)),
            radii: CornerRadii::uniform(8.0),
            stroke: Some(Stroke::new(2.0)),
        },
        None,
    ));
    children.push(support::text_node(
        1,
        "Hello",
        Rect {
            x: 64.0,
            y: 10.0,
            width: 80.0,
            height: 24.0,
        },
        14.0,
    ));
    children.push(offscreen_effect_card(
        (64.0, 36.0),
        (72.0, 28.0),
        RenderEffect::blur(4.0),
        Color(0.85, 0.45, 0.25, 1.0),
        "Blur",
    ));
    children.push(offscreen_effect_card(
        (144.0, 8.0),
        (88.0, 56.0),
        RenderEffect::runtime_shader(sampled_app_shader_variant(0)),
        Color(0.35, 0.72, 0.52, 1.0),
        "Shader",
    ));
    children.push(glass_node(&large_flat_glass()));
    support::page_graph(WIDTH, HEIGHT, children)
}

pub(crate) fn six_shader_scene(first_tag: usize) -> LayerNode {
    let mut children = support::striped_page(WIDTH, HEIGHT);
    for idx in 0..6 {
        let col = (idx % 3) as f32;
        let row = (idx / 3) as f32;
        children.push(offscreen_effect_card(
            (12.0 + col * 106.0, 16.0 + row * 120.0),
            (92.0, 96.0),
            RenderEffect::runtime_shader(sampled_app_shader_variant(first_tag + idx)),
            Color(0.25 + col * 0.2, 0.45 + row * 0.2, 0.75, 1.0),
            &format!("S{idx}"),
        ));
    }
    support::page_graph(WIDTH, HEIGHT, children)
}

pub(crate) fn device_with_driver_cache(label: &str) -> support::device::HeadlessDevice {
    device_dropping(wgpu::Features::empty(), label)
}

pub(crate) fn device_without_driver_cache(label: &str) -> support::device::HeadlessDevice {
    device_dropping(wgpu::Features::PIPELINE_CACHE, label)
}

fn device_dropping(features: wgpu::Features, label: &str) -> support::device::HeadlessDevice {
    support::device::HeadlessDevice::request_without_features(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        label,
        features,
    )
    .expect("GPU required")
}

pub(crate) fn wait_for_cache_file(path: &Path) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !fs::read(path).is_ok_and(|bytes| !bytes.is_empty()) {
        assert!(
            std::time::Instant::now() < deadline,
            "pipeline cache was never written: {}",
            path.display()
        );
        #[expect(
            clippy::disallowed_methods,
            reason = "the test polls for a file that a compile thread writes"
        )]
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn assert_settled_frame(label: &str, stats: &cranpose_render_wgpu::RenderStatsSnapshot) {
    assert!(
        stats.pipelines_settled(),
        "{label}: frame must settle with zero placeholders/stand-ins: {stats:?}"
    );
    assert_eq!(stats.placeholder_draws, 0, "{label}: {stats:?}");
    assert_eq!(stats.instant_draws, 0, "{label}: {stats:?}");
    assert_eq!(stats.shape_pipeline_fallback_draws, 0, "{label}: {stats:?}");
    assert_eq!(
        stats.shader_pipeline_fallback_draws, 0,
        "{label}: {stats:?}"
    );
    assert_eq!(stats.kept_stand_in_pixels, 0, "{label}: {stats:?}");
}

pub(crate) fn built_in_shape_and_blur_scene() -> LayerNode {
    let mut children = support::striped_page(WIDTH, HEIGHT);
    children.push(support::draw_node(
        DrawPrimitive::RoundRect {
            rect: Rect {
                x: 8.0,
                y: 8.0,
                width: 48.0,
                height: 48.0,
            },
            brush: Brush::solid(Color(0.2, 0.6, 0.9, 1.0)),
            radii: CornerRadii::uniform(8.0),
            stroke: Some(Stroke::new(2.0)),
        },
        None,
    ));
    children.push(support::text_node(
        1,
        "Hello",
        Rect {
            x: 64.0,
            y: 10.0,
            width: 80.0,
            height: 24.0,
        },
        14.0,
    ));
    children.push(offscreen_effect_card(
        (64.0, 36.0),
        (72.0, 28.0),
        RenderEffect::blur(4.0),
        Color(0.85, 0.45, 0.25, 1.0),
        "Blur",
    ));
    support::page_graph(WIDTH, HEIGHT, children)
}

// Even with a driver `PIPELINE_CACHE` (`Cached`), Frame 0 must never compile
// unbuilt pipelines synchronously on the present/frame thread (#1947). When
// workers have not finished yet, Frame 0 draws stand-ins/placeholders with
// zero present-thread compiles and settles pixel-identically once workers land.
#[test]
fn cached_second_start_never_compiles_on_frame0_and_settles_identically() {
    let _lock = support::gpu_test_lock();
    let _folds = GlassFolds::set(true);
    let scene = multi_pipeline_scene();
    let files = CacheFiles::new();
    let cache = files.select("second-start-cached.bin");

    let first_device = device_with_driver_cache("second-start-cached-first");
    if !first_device
        .device()
        .features()
        .contains(wgpu::Features::PIPELINE_CACHE)
    {
        return;
    }
    let mut first = support::LockedRenderer::on_device_compiling_in_background(&first_device);
    let expected = support::capture_graph_settled(&mut first, &scene, WIDTH, HEIGHT);
    drop(first);
    drop(first_device);
    wait_for_cache_file(&cache);

    let (stats0_held, frame1_held, stats1_held, created0_held, folded0_held, frame1_builds_held) = {
        let hold = CompileHoldGuard::install();
        let device = device_with_driver_cache("second-start-cached-held");
        let mut relaunch = support::LockedRenderer::on_device_compiling_in_background(&device);
        let before0 = pipelines_created();
        let folded_before0 = shader_stages_folded();
        let _frame0 = support::capture_graph(&mut relaunch, &scene, WIDTH, HEIGHT);
        let created0 = pipelines_created() - before0;
        let folded0 = shader_stages_folded() - folded_before0;
        let stats0 = relaunch.last_frame_stats().expect("held frame 0 stats");
        assert!(
            !stats0.pipelines_settled() && relaunch.awaits_pipelines(),
            "cached held: Frame 0 must stand in until workers finish: {stats0:?}"
        );
        drop(hold);
        assert!(relaunch.wait_for_background_pipelines(Duration::from_secs(30)));
        let before_frame1 = pipelines_created();
        let frame1 = support::capture_graph(&mut relaunch, &scene, WIDTH, HEIGHT);
        let frame1_builds = pipelines_created() - before_frame1;
        let stats1 = relaunch.last_frame_stats().expect("held frame 1 stats");
        drop(relaunch);
        drop(device);
        (stats0, frame1, stats1, created0, folded0, frame1_builds)
    };

    let (frame_warmed, stats_warmed, created0_warmed, frame1_builds_warmed) = {
        let device = device_with_driver_cache("second-start-cached-warmed");
        let mut relaunch = support::LockedRenderer::on_device_compiling_in_background(&device);
        assert!(relaunch.wait_for_background_pipelines(Duration::from_secs(30)));
        let before0 = pipelines_created();
        let _frame0 = support::capture_graph(&mut relaunch, &scene, WIDTH, HEIGHT);
        let created0 = pipelines_created() - before0;
        assert!(relaunch.wait_for_background_pipelines(Duration::from_secs(30)));
        let before_frame1 = pipelines_created();
        let frame1 = support::capture_graph(&mut relaunch, &scene, WIDTH, HEIGHT);
        let frame1_builds = pipelines_created() - before_frame1;
        let stats1 = relaunch.last_frame_stats().expect("warmed frame 1 stats");
        drop(relaunch);
        drop(device);
        (frame1, stats1, created0, frame1_builds)
    };

    assert_eq!(
        created0_held, 0,
        "cached held: present thread must compile 0 pipelines on Frame 0: {stats0_held:?}"
    );
    assert_eq!(
        folded0_held, 0,
        "cached held: present thread must fold 0 shader stages on Frame 0: {stats0_held:?}"
    );
    assert_eq!(
        created0_warmed, 0,
        "cached warmed: present thread must compile 0 pipelines on Frame 0"
    );
    assert_settled_frame("cached held Frame 1", &stats1_held);
    assert_settled_frame("cached warmed Frame 1", &stats_warmed);
    assert_eq!(frame1_builds_held, 0);
    assert_eq!(frame1_builds_warmed, 0);
    support::assert_same_bytes(
        "cached held Frame 1 vs expected",
        WIDTH,
        &frame1_held.pixels,
        &expected.pixels,
    );
    support::assert_same_bytes(
        "cached warmed Frame 1 vs expected",
        WIDTH,
        &frame_warmed.pixels,
        &expected.pixels,
    );
}

// On Vulkan with `PIPELINE_CACHE` + `PASSTHROUGH_SHADERS`, a second start loads
// folded shader stages directly from `.spv.bin` with zero runtime WGSL folding
// (`shader_stages_folded == 0`, `spirv_cache_hits > 0`), and a mismatched build
// key invalidates `.spv.bin` cleanly and falls back to Naga without crashing.
#[test]
fn vulkan_second_start_loads_folded_stages_from_spirv_cache_without_parsing() {
    let _lock = support::gpu_test_lock();
    let scene = built_in_shape_and_blur_scene();
    let files = CacheFiles::new();
    let cache = files.select("second-start-spirv.bin");
    let spv_cache = cache.with_file_name("second-start-spirv.spv.bin");

    let first_device = device_with_driver_cache("second-start-spirv-first");
    let features = first_device.device().features();
    if first_device.device().adapter_info().backend != wgpu::Backend::Vulkan
        || !features.contains(wgpu::Features::PIPELINE_CACHE)
        || !features.contains(wgpu::Features::PASSTHROUGH_SHADERS)
    {
        return;
    }

    let folded_before_first = shader_stages_folded();
    let expected = {
        let mut first = support::LockedRenderer::on_device_compiling_in_background(&first_device);
        let frame = support::capture_graph_settled(&mut first, &scene, WIDTH, HEIGHT);
        drop(first);
        frame
    };
    drop(first_device);
    wait_for_cache_file(&cache);
    wait_for_cache_file(&spv_cache);
    assert!(
        shader_stages_folded() > folded_before_first,
        "first start must fold and persist runtime shape stages"
    );

    // Second start: warm-up workers hit `.spv.bin` with zero runtime WGSL parses/folds.
    {
        let folded_before = shader_stages_folded();
        let hits_before = spirv_cache_hits();
        let device = device_with_driver_cache("second-start-spirv-cached");
        let mut relaunch = support::LockedRenderer::on_device_compiling_in_background(&device);
        assert!(
            relaunch.wait_for_background_pipelines(Duration::from_secs(30)),
            "the cached warm-ups finish off-frame"
        );
        let frame0_builds_before = pipelines_created();
        let frame0 = support::capture_graph(&mut relaunch, &scene, WIDTH, HEIGHT);
        let frame0_builds = pipelines_created() - frame0_builds_before;
        let stats0 = relaunch.last_frame_stats().expect("spirv cached frame 0");
        drop(relaunch);
        drop(device);
        assert_eq!(
            shader_stages_folded(),
            folded_before,
            "second start on Vulkan must fold 0 shader stages when .spv.bin matches"
        );
        assert!(
            spirv_cache_hits() > hits_before,
            "second start on Vulkan must load stages from persisted .spv.bin"
        );
        assert_eq!(
            frame0_builds, 0,
            "warmed second start must create 0 pipelines on Frame 0"
        );
        assert_settled_frame("spirv cached Frame 0", &stats0);
        support::assert_same_bytes(
            "spirv cached Frame 0 vs expected",
            WIDTH,
            &frame0.pixels,
            &expected.pixels,
        );
    }

    // Mutate header build_key (bytes 8..16): `.spv.bin` must invalidate cleanly,
    // fall back to Naga folding, render identically, and rewrite a fresh `.spv.bin`.
    let mut stale_spv = fs::read(&spv_cache).expect("read .spv.bin");
    assert!(stale_spv.len() > 24, ".spv.bin must hold header + payload");
    stale_spv[8] ^= 0xff;
    fs::write(&spv_cache, &stale_spv).expect("write stale build_key .spv.bin");

    {
        let folded_before = shader_stages_folded();
        let hits_before = spirv_cache_hits();
        let device = device_with_driver_cache("second-start-spirv-invalidated");
        let mut relaunch = support::LockedRenderer::on_device_compiling_in_background(&device);
        assert!(
            relaunch.wait_for_background_pipelines(Duration::from_secs(30)),
            "the refolded warm-ups finish off-frame"
        );
        let frame0 = support::capture_graph(&mut relaunch, &scene, WIDTH, HEIGHT);
        drop(relaunch);
        drop(device);
        assert_eq!(
            spirv_cache_hits(),
            hits_before,
            "stale build_key in .spv.bin must produce 0 SPIR-V cache hits"
        );
        assert!(
            shader_stages_folded() > folded_before,
            "stale build_key in .spv.bin must fall back to Naga stage folding"
        );
        support::assert_same_bytes(
            "spirv invalidated Frame 0 vs expected",
            WIDTH,
            &frame0.pixels,
            &expected.pixels,
        );
    }
    let refreshed = fs::read(&spv_cache).expect("read refreshed .spv.bin");
    assert_ne!(
        refreshed, stale_spv,
        "invalidated .spv.bin must be overwritten with fresh build_key entries on persist"
    );
}

// A composite that a launch draws through the instant stand-in, and draws
// itself only after the depth gate opens, still records the no-depth blit the
// next launch's Frame 0 needs.
#[test]
fn a_blit_drawn_through_a_stand_in_is_built_ahead_on_the_next_launch() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("stand-in-blit.bin");
    let stripes = || support::page_graph(WIDTH, HEIGHT, support::striped_page(WIDTH, HEIGHT));
    let with_card = || {
        let mut children = support::striped_page(WIDTH, HEIGHT);
        children.push(offscreen_card((64.0, 36.0), (72.0, 28.0), None, |bounds| {
            vec![support::solid_rect(bounds, Color::from_rgb_u8(230, 90, 60))]
        }));
        support::page_graph(WIDTH, HEIGHT, children)
    };

    let first_device = device_with_driver_cache("stand-in-blit-first");
    let features = first_device.device().features();
    if first_device.device().adapter_info().backend != wgpu::Backend::Vulkan
        || !features.contains(wgpu::Features::PIPELINE_CACHE)
    {
        return;
    }
    let expected = {
        let mut first = support::LockedRenderer::on_device_compiling_in_background(&first_device);
        assert!(first.wait_for_background_pipelines(Duration::from_secs(30)));
        let hold = CompileHoldGuard::install();
        support::capture_graph(&mut first, &stripes(), WIDTH, HEIGHT);
        drop(hold);
        assert!(first.wait_for_background_pipelines(Duration::from_secs(30)));

        let hold = CompileHoldGuard::install();
        support::capture_graph(&mut first, &with_card(), WIDTH, HEIGHT);
        let held = first.last_frame_stats().expect("held card frame");
        drop(hold);
        assert_eq!(
            (held.depth_passes, held.instant_draws, held.composite_passes),
            (0, 1, 0),
            "the card's blit draws through the instant stand-in before depth opens: {held:?}"
        );
        assert!(first.wait_for_background_pipelines(Duration::from_secs(30)));
        let settled = support::capture_graph_settled(&mut first, &with_card(), WIDTH, HEIGHT);
        let stats = first.last_frame_stats().expect("settled card frame");
        assert!(
            stats.depth_passes > 0,
            "the settled card draws its own blit with depth: {stats:?}"
        );
        drop(first);
        settled
    };
    drop(first_device);
    wait_for_cache_file(&cache);

    let (frame0, stats0) = {
        let device = device_with_driver_cache("stand-in-blit-relaunch");
        let mut relaunch = support::LockedRenderer::on_device_compiling_in_background(&device);
        assert!(relaunch.wait_for_background_pipelines(Duration::from_secs(30)));
        let hold = CompileHoldGuard::install();
        let frame0 = support::capture_graph(&mut relaunch, &with_card(), WIDTH, HEIGHT);
        let stats0 = relaunch.last_frame_stats().expect("relaunch frame 0");
        drop(hold);
        drop(relaunch);
        (frame0, stats0)
    };
    assert_eq!(
        stats0.instant_draws, 0,
        "the relaunch built the no-depth blit ahead: {stats0:?}"
    );
    assert_settled_frame("relaunch frame 0", &stats0);
    support::assert_same_bytes(
        "relaunch frame 0 vs first launch",
        WIDTH,
        &frame0.pixels,
        &expected.pixels,
    );
}

// Without a driver `PIPELINE_CACHE` (`Compiled`, as on iOS Simulator Metal and
// Windows DX12), Frame 0 must never block to compile shaders inline (#1947).
// Instead, Frame 0 draws identical instant stand-ins whether zero or some
// recorded warm-ups landed beforehand, and the scene swaps its exact pipelines
// in together once the full required set finishes compiling.
#[derive(Clone, Copy)]
enum CompiledOrder {
    HeldBeforeFrame0,
    WarmedBeforeFrame0,
}

fn run_compiled_relaunch_order(
    scene: &LayerNode,
    order: CompiledOrder,
) -> (
    cranpose_render_wgpu::RenderStatsSnapshot,
    cranpose_render_wgpu::CapturedFrame,
    cranpose_render_wgpu::RenderStatsSnapshot,
) {
    let (label, device_label) = match order {
        CompiledOrder::HeldBeforeFrame0 => ("held", "second-start-compiled-held"),
        CompiledOrder::WarmedBeforeFrame0 => ("warmed", "second-start-compiled-warmed"),
    };
    let hold_before =
        matches!(order, CompiledOrder::HeldBeforeFrame0).then(CompileHoldGuard::install);
    let device = device_without_driver_cache(device_label);
    let mut relaunch = support::LockedRenderer::on_device_compiling_in_background(&device);
    let hold_during = if hold_before.is_some() {
        hold_before
    } else {
        assert!(
            relaunch.wait_for_background_pipelines(Duration::from_secs(30)),
            "builds end in time"
        );
        Some(CompileHoldGuard::install())
    };
    let before0 = pipelines_created();
    let _frame0 = support::capture_graph(&mut relaunch, scene, WIDTH, HEIGHT);
    let created0 = pipelines_created() - before0;
    let stats0 = relaunch.last_frame_stats().expect("frame 0 stats");
    assert_eq!(
        created0, 0,
        "compiled {label}: Frame 0 must never compile pipelines synchronously: {stats0:?}"
    );
    assert!(
        !stats0.pipelines_settled() && relaunch.awaits_pipelines(),
        "compiled {label}: Frame 0 must stand in until full set is ready: {stats0:?}"
    );
    assert!(
        relaunch.needs_frame_warmup(),
        "compiled {label}: headless renderer without wake callback must ask for swap-in frame"
    );
    drop(hold_during);
    assert!(
        relaunch.wait_for_background_pipelines(Duration::from_secs(30)),
        "builds end in time"
    );
    assert!(
        relaunch.needs_frame_warmup(),
        "compiled {label}: completing awaited pipelines must wake the swap-in frame"
    );
    let frame1 = support::capture_graph(&mut relaunch, scene, WIDTH, HEIGHT);
    let stats1 = relaunch.last_frame_stats().expect("frame 1 stats");
    drop(relaunch);
    drop(device);
    (stats0, frame1, stats1)
}

#[test]
fn compiled_second_start_never_compiles_on_frame0_and_swaps_in_atomically() {
    let _lock = support::gpu_test_lock();
    let _folds = GlassFolds::set(true);
    let scene = multi_pipeline_scene();
    let files = CacheFiles::new();
    let cache = files.select("second-start-compiled.bin");

    let first_device = device_without_driver_cache("second-start-compiled-first");
    let mut first = support::LockedRenderer::on_device_compiling_in_background(&first_device);
    let expected = support::capture_graph_settled(&mut first, &scene, WIDTH, HEIGHT);
    drop(first);
    drop(first_device);
    wait_for_cache_file(&cache);

    let (stats0_held, frame1_held, stats1_held) =
        run_compiled_relaunch_order(&scene, CompiledOrder::HeldBeforeFrame0);
    let (stats0_warmed, frame1_warmed, stats1_warmed) =
        run_compiled_relaunch_order(&scene, CompiledOrder::WarmedBeforeFrame0);

    assert_eq!(
        stats0_held.pass_count, stats0_warmed.pass_count,
        "compiled: Frame 0 pass count must not depend on compile order \
         (held={stats0_held:?}, warmed={stats0_warmed:?})"
    );
    for (label, stats) in [("held", &stats0_held), ("warmed", &stats0_warmed)] {
        assert_eq!(
            stats.effect_applies, 0,
            "compiled {label}: Frame 0 must not leak partial exact effects: {stats:?}"
        );
        assert_eq!(
            stats.blur_passes, 0,
            "compiled {label}: Frame 0 must not leak partial exact blurs: {stats:?}"
        );
        assert_eq!(
            stats.shader_specialized_draws, 0,
            "compiled {label}: Frame 0 must not leak partial exact shaders: {stats:?}"
        );
    }
    assert!(
        stats0_held.placeholder_draws > 0 && stats0_warmed.placeholder_draws > 0,
        "compiled: Frame 0 must stand in for the awaited exact pipelines across both compile orders          (held={stats0_held:?}, warmed={stats0_warmed:?})"
    );
    assert_settled_frame("compiled held Frame 1", &stats1_held);
    assert_settled_frame("compiled warmed Frame 1", &stats1_warmed);
    assert!(
        stats1_warmed.pass_count <= stats1_held.pass_count,
        "compiled: warmed Frame 1 must not exceed held Frame 1 pass count \
         (held={stats1_held:?}, warmed={stats1_warmed:?})"
    );
    support::assert_same_bytes(
        "compiled held Frame 1 vs expected",
        WIDTH,
        &frame1_held.pixels,
        &expected.pixels,
    );
    support::assert_same_bytes(
        "compiled warmed Frame 1 vs expected",
        WIDTH,
        &frame1_warmed.pixels,
        &expected.pixels,
    );
}

fn collect_swapchain_trace(
    renderer: &mut support::LockedRenderer,
    images: &[(wgpu::Texture, wgpu::TextureView)],
    presented_frames: &mut Vec<(u32, u32, bool)>,
) {
    support::settle_swapchain_images(renderer, images, [true, false, false], 1, |s| {
        presented_frames.push((
            s.placeholder_draws,
            s.shader_specialized_draws,
            s.pipelines_settled(),
        ));
    });
}

// Across a multi-shader scene on a 3-image swapchain, finishing individual
// shaders one by one in the background must never trigger partial intermediate
// redraws: every presented frame shows either the full stand-in set or the full
// settled set, swapping in together once all shaders finish.
#[test]
fn atomic_swap_in_prevents_partial_intermediate_frames_across_multiple_shaders() {
    let _lock = support::gpu_test_lock();
    let scene = six_shader_scene(10);
    let ref_device = device_without_driver_cache("atomic-swap-ref");
    let mut ref_renderer = support::LockedRenderer::on_device(&ref_device);
    let expected = support::capture_graph(&mut ref_renderer, &scene, WIDTH, HEIGHT);
    drop(ref_renderer);
    drop(ref_device);

    let device = device_without_driver_cache("atomic-swap-run");
    let images: Vec<_> = (0..3)
        .map(|_| support::swapchain_target(device.device(), WIDTH, HEIGHT))
        .collect();
    let mut renderer = support::LockedRenderer::on_device_compiling_in_background(&device);
    renderer.scene_mut().describe(&scene);

    let hold = CompileHoldGuard::install();
    let before0 = pipelines_created();
    support::draw_settled(&mut renderer, |r| {
        r.render_swapchain_image_for_tests(&images[0].0, &images[0].1, 0, 3, false)
    })
    .expect("frame 0");
    let created0 = pipelines_created() - before0;
    let stats0 = renderer.last_frame_stats().expect("frame 0 stats");
    assert_eq!(
        created0, 0,
        "Frame 0 must not compile shaders inline: {stats0:?}"
    );
    assert!(
        stats0.placeholder_draws >= 6,
        "Frame 0 must draw placeholders for all 6 held shaders: {stats0:?}"
    );
    let stand_in_shader_placeholders = stats0.placeholder_draws.min(12);
    drop(hold);

    let mut presented_frames = vec![(
        stats0.placeholder_draws,
        stats0.shader_specialized_draws,
        stats0.pipelines_settled(),
    )];
    collect_swapchain_trace(&mut renderer, &images, &mut presented_frames);

    for (frame_idx, &(placeholders, specialized_shaders, settled)) in
        presented_frames.iter().enumerate()
    {
        assert!(
            (placeholders >= stand_in_shader_placeholders && specialized_shaders == 0 && !settled)
                || (placeholders == 0 && settled),
            "frame {frame_idx} exposed partial shader swap-in              (placeholders={placeholders}, specialized_shaders={specialized_shaders}, settled={settled}):              trace={presented_frames:?}"
        );
    }
    assert!(
        presented_frames.len() <= 6,
        "3-image swapchain must settle in at most 1 stand-in wave + 1 atomic swap-in wave (<= 6 frames):          trace={presented_frames:?}"
    );
    let settled = support::capture_graph(&mut renderer, &scene, WIDTH, HEIGHT);
    drop(renderer);
    drop(device);
    support::assert_same_bytes(
        "atomic swap-in settled pixels",
        WIDTH,
        &settled.pixels,
        &expected.pixels,
    );
}

fn blurred_backdrop(shape: LayerShape) -> RenderNode {
    let bounds = Rect::from_size(Size::new(160.0, 90.0));
    RenderNode::Layer(Box::new(shared_test_support::layer_node(
        bounds,
        ProjectiveTransform::translation(20.0, 24.0),
        GraphicsLayer {
            backdrop_effect: Some(RenderEffect::blur(4.0)),
            shape,
            clip: true,
            ..GraphicsLayer::default()
        },
        vec![support::solid_rect(bounds, Color(1.0, 1.0, 1.0, 0.15))],
    )))
}

fn wide_drop_shadow(cutout: bool) -> RenderNode {
    let shape = Box::new(DrawPrimitive::Rect {
        rect: Rect {
            x: 90.0,
            y: 90.0,
            width: 140.0,
            height: 80.0,
        },
        brush: Brush::solid(Color(0.0, 0.0, 0.0, 0.8)),
        stroke: None,
    });
    support::draw_node(
        DrawPrimitive::Shadow(ShadowPrimitive::Drop {
            cutout: cutout.then(|| shape.clone()),
            shape,
            blur_radius: 24.0,
            blend_mode: BlendMode::SrcOver,
        }),
        None,
    )
}

// A launch leaves an effect out while its blur compiles. The blit that draws the
// blur's result lands with it, and so does the shape that cuts a shadow's hole:
// the next frame draws the effect whole, waits for no build of its own and
// leaves no further frame to redraw the scene. The first frame comes before the
// builds that the renderer starts with land, or after.
#[test]
fn a_left_out_blur_is_drawn_whole_by_the_frame_after_it_lands() {
    let _lock = support::gpu_test_lock();
    let rounded = LayerShape::Rounded(RoundedCornerShape::uniform(12.0));
    for (label, left_out) in [
        ("backdrop", blurred_backdrop(LayerShape::Rectangle)),
        ("rounded backdrop", blurred_backdrop(rounded)),
        ("wide shadow", wide_drop_shadow(false)),
        ("wide shadow around its shape", wide_drop_shadow(true)),
    ] {
        let mut children = support::striped_page(WIDTH, HEIGHT);
        children.push(left_out);
        let scene = support::page_graph(WIDTH, HEIGHT, children);
        for renderer_landed in [false, true] {
            assert_drawn_whole_once_landed(label, &scene, renderer_landed);
        }
    }
}

fn assert_drawn_whole_once_landed(label: &str, scene: &LayerNode, renderer_landed: bool) {
    let label = format!("{label}, stand-ins landed first: {renderer_landed}");
    let landed = Duration::from_secs(30);
    let start = (!renderer_landed).then(CompileHoldGuard::install);
    let device = device_without_driver_cache("left-out-blur");
    let mut renderer = support::LockedRenderer::on_device_compiling_in_background(&device);
    assert!(
        !renderer_landed || renderer.wait_for_background_pipelines(landed),
        "{label}"
    );

    let hold = CompileHoldGuard::install();
    drop(start);
    let _frame0 = support::capture_graph(&mut renderer, scene, WIDTH, HEIGHT);
    let stats0 = renderer.last_frame_stats().expect("frame 0 stats");
    assert_eq!(stats0.blur_passes, 0, "{label}: {stats0:?}");
    drop(hold);
    assert!(renderer.wait_for_background_pipelines(landed), "{label}");

    let hold = CompileHoldGuard::install();
    let _frame1 = support::capture_graph(&mut renderer, scene, WIDTH, HEIGHT);
    let stats1 = renderer.last_frame_stats().expect("frame 1 stats");
    drop(hold);
    drop(renderer);
    assert!(stats1.blur_passes > 0, "{label}: {stats1:?}");
    // A general shape pipeline may still draw for its specialization: its
    // pixels are final, and only these stand-ins redraw the scene.
    let redrawn_stand_ins = (
        stats1.placeholder_draws,
        stats1.instant_draws,
        stats1.kept_stand_in_pixels,
    );
    assert_eq!(redrawn_stand_ins, (0, 0, 0), "{label}: {stats1:?}");
}

// Fresh installs and updated builds stay `Cold`: when background compiles are
// held, Frame 0 draws stand-ins/placeholders instead of stalling synchronously.
#[test]
fn cold_and_updated_starts_still_defer_uncompiled_pipelines() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("cold-and-updated.bin");
    let scene = multi_pipeline_scene();

    {
        let hold = CompileHoldGuard::install();
        let device = device_without_driver_cache("cold-fresh");
        let mut fresh = support::LockedRenderer::on_device_compiling_in_background(&device);
        let _frame = support::capture_graph(&mut fresh, &scene, WIDTH, HEIGHT);
        let stats = fresh.last_frame_stats().expect("fresh frame 0 stats");
        drop(hold);
        drop(fresh);
        drop(device);
        assert!(
            !stats.pipelines_settled(),
            "fresh install under held compiler must draw stand-ins rather than compile synchronously: {stats:?}"
        );
    }

    {
        let device = device_without_driver_cache("cold-record");
        let mut first = support::LockedRenderer::on_device_compiling_in_background(&device);
        support::capture_graph_settled(&mut first, &scene, WIDTH, HEIGHT);
        drop(first);
        drop(device);
        wait_for_cache_file(&cache);
    }
    let mut bytes = fs::read(&cache).expect("read recorded cache");
    bytes[0] ^= 0xff;
    fs::write(&cache, bytes).expect("write updated-build cache");

    {
        let hold = CompileHoldGuard::install();
        let device = device_without_driver_cache("cold-updated");
        let mut updated = support::LockedRenderer::on_device_compiling_in_background(&device);
        let _frame = support::capture_graph(&mut updated, &scene, WIDTH, HEIGHT);
        let stats = updated.last_frame_stats().expect("updated frame 0 stats");
        drop(hold);
        drop(updated);
        drop(device);
        assert!(
            !stats.pipelines_settled(),
            "updated build under held compiler must stay cold and draw stand-ins: {stats:?}"
        );
    }
}

// `build_first_screen_pipelines` (used on WebGPU and WebGL) must also build the
// recorded flat-interior liquid glass pipeline ahead of Frame 0.
fn assert_records_build_interior_ahead(glass: &Glass, label: &str) {
    let _lock = support::gpu_test_lock();
    let _folds = GlassFolds::set(true);
    let clock = cranpose_render_wgpu::pipeline_disk_cache::FirstScreenClock::install();
    let earlier_device = device_without_driver_cache("glass-interior-earlier");
    let mut earlier = support::LockedRenderer::on_device(&earlier_device);
    let mut children = support::striped_page(WIDTH, HEIGHT);
    children.push(glass_node(glass));
    let page = support::page_graph(WIDTH, HEIGHT, children);
    let expected = support::capture_graph(&mut earlier, &page, WIDTH, HEIGHT);
    clock.advance(Duration::from_secs(3));
    let records = earlier
        .first_screen_pipelines()
        .expect("first screen records after 2s window");
    drop(earlier);
    drop(earlier_device);
    assert!(
        records
            .windows(label.len())
            .any(|window| window == label.as_bytes()),
        "test scene must exercise and record {label}"
    );

    let later_device = device_without_driver_cache("glass-interior-later");
    let mut later = support::LockedRenderer::on_device(&later_device);
    later.build_first_screen_pipelines(&records, (WIDTH, HEIGHT));
    support::capture_graph(
        &mut later,
        &support::page_graph(WIDTH, HEIGHT, Vec::new()),
        WIDTH,
        HEIGHT,
    );
    let before = pipelines_created();
    let frame = support::capture_graph(&mut later, &page, WIDTH, HEIGHT);
    let built = pipelines_created() - before;
    drop(later);
    drop(later_device);
    assert_eq!(
        built, 0,
        "first-screen records must build {label} and backdrop pipelines ahead"
    );
    assert_eq!(
        frame.pixels, expected.pixels,
        "the second start draws {label} as the first did"
    );
}

#[test]
fn first_screen_records_build_glass_interior_ahead() {
    assert_records_build_interior_ahead(&large_flat_glass(), "effect/liquid-glass-interior");
}

#[test]
fn first_screen_records_build_the_interior_of_a_pane_ahead() {
    let glass = large_flat_glass()
        .tint_amount(GlassTintAmount::from_percent(50.0).expect("a valid amount"))
        .pane_blur_radius(24.0)
        .surface_refraction(4.0);
    assert_records_build_interior_ahead(&glass, "effect/liquid-glass-interior-pane");
}
