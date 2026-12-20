use std::{fs, path::Path, time::Duration};

use cranpose_liquid::{Glass, GlassDynamics, GlassFaceTone, LiquidColors, LiquidShape};
use cranpose_render_common::{
    Renderer,
    graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode},
};
use cranpose_render_wgpu::{CompileHoldGuard, pipelines_created};
use cranpose_ui_graphics::{
    Brush, Color, CompositingStrategy, CornerRadii, DrawPrimitive, GraphicsLayer,
    RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader, ShaderPlaceholder, Size,
    Stroke,
};

use crate::{
    pipeline_cache_lifecycle::CacheFiles,
    shared_test_support,
    support::{self, glass_page::GlassFolds},
};

const WIDTH: u32 = 340;
const HEIGHT: u32 = 280;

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

fn offscreen_effect_card(
    origin: (f32, f32),
    size: (f32, f32),
    effect: RenderEffect,
    bg: Color,
    label: &str,
) -> RenderNode {
    let bounds = Rect::from_size(Size::new(size.0, size.1));
    let mut layer = shared_test_support::layer_node(
        bounds,
        ProjectiveTransform::translation(origin.0, origin.1),
        GraphicsLayer {
            render_effect: Some(effect),
            compositing_strategy: CompositingStrategy::Offscreen,
            ..GraphicsLayer::default()
        },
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
        ],
    );
    layer.isolation.explicit_offscreen = true;
    layer.cache_policy = CachePolicy::Offscreen;
    RenderNode::Layer(Box::new(layer))
}

fn large_flat_glass_pane() -> RenderNode {
    let colors = LiquidColors::dark(Color::from_rgb_u8(120, 140, 255));
    let effect = Glass::regular()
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
        .backdrop_effect(&colors, 1.0, GlassDynamics::default());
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
    children.push(large_flat_glass_pane());
    support::page_graph(WIDTH, HEIGHT, children)
}

fn six_shader_scene() -> LayerNode {
    let mut children = support::striped_page(WIDTH, HEIGHT);
    for idx in 0..6 {
        let col = (idx % 3) as f32;
        let row = (idx / 3) as f32;
        children.push(offscreen_effect_card(
            (12.0 + col * 106.0, 16.0 + row * 120.0),
            (92.0, 96.0),
            RenderEffect::runtime_shader(sampled_app_shader_variant(10 + idx)),
            Color(0.25 + col * 0.2, 0.45 + row * 0.2, 0.75, 1.0),
            &format!("S{idx}"),
        ));
    }
    support::page_graph(WIDTH, HEIGHT, children)
}

fn device_for_mode(with_pipeline_cache: bool, label: &str) -> support::device::HeadlessDevice {
    let drop_features = if with_pipeline_cache {
        wgpu::Features::empty()
    } else {
        wgpu::Features::PIPELINE_CACHE
    };
    support::device::HeadlessDevice::request_without_features(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        label,
        drop_features,
    )
    .expect("GPU required")
}

fn wait_for_cache_file(path: &Path) {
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

// With a driver `PIPELINE_CACHE` (`Cached`), relaunch Frame 0 loads cached
// binaries identically whether warm-ups finished before Frame 0 or not.
#[test]
fn cached_second_start_is_compile_order_invariant() {
    let _lock = support::gpu_test_lock();
    let _folds = GlassFolds::set(true);
    let scene = multi_pipeline_scene();
    let files = CacheFiles::new();
    let cache = files.select("second-start-cached.bin");

    let first_device = device_for_mode(true, "second-start-cached-first");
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

    let (frame_held, stats_held, frame1_builds_held) = {
        let hold = CompileHoldGuard::install();
        let device = device_for_mode(true, "second-start-cached-held");
        let mut relaunch = support::LockedRenderer::on_device_compiling_in_background(&device);
        let frame0 = support::capture_graph(&mut relaunch, &scene, WIDTH, HEIGHT);
        let stats0 = relaunch.last_frame_stats().expect("held frame 0 stats");
        drop(hold);
        support::wait_for_background_compiler_idle();
        let before_frame1 = pipelines_created();
        let _frame1 = support::capture_graph(&mut relaunch, &scene, WIDTH, HEIGHT);
        let frame1_builds = pipelines_created() - before_frame1;
        drop(relaunch);
        drop(device);
        (frame0, stats0, frame1_builds)
    };

    let (frame_warmed, stats_warmed, frame1_builds_warmed) = {
        let device = device_for_mode(true, "second-start-cached-warmed");
        let mut relaunch = support::LockedRenderer::on_device_compiling_in_background(&device);
        support::wait_for_background_compiler_idle();
        let frame0 = support::capture_graph(&mut relaunch, &scene, WIDTH, HEIGHT);
        let stats0 = relaunch.last_frame_stats().expect("warmed frame 0 stats");
        let before_frame1 = pipelines_created();
        let _frame1 = support::capture_graph(&mut relaunch, &scene, WIDTH, HEIGHT);
        let frame1_builds = pipelines_created() - before_frame1;
        drop(relaunch);
        drop(device);
        (frame0, stats0, frame1_builds)
    };

    assert_settled_frame("cached held", &stats_held);
    assert_settled_frame("cached warmed", &stats_warmed);
    assert_eq!(
        stats_held.pass_count, stats_warmed.pass_count,
        "cached: Frame 0 pass count must not depend on compile completion order \
         (held={stats_held:?}, warmed={stats_warmed:?})"
    );
    assert_eq!(frame1_builds_held, 0);
    assert_eq!(frame1_builds_warmed, 0);
    support::assert_same_bytes(
        "cached held vs expected",
        WIDTH,
        &frame_held.pixels,
        &expected.pixels,
    );
    support::assert_same_bytes(
        "cached warmed vs expected",
        WIDTH,
        &frame_warmed.pixels,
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
    let device = device_for_mode(false, device_label);
    let mut relaunch = support::LockedRenderer::on_device_compiling_in_background(&device);
    let hold_during = if hold_before.is_some() {
        hold_before
    } else {
        support::wait_for_background_compiler_idle();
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
    support::wait_for_background_compiler_idle();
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

    let first_device = device_for_mode(false, "second-start-compiled-first");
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
    let scene = six_shader_scene();
    let ref_device = device_for_mode(false, "atomic-swap-ref");
    let mut ref_renderer = support::LockedRenderer::on_device(&ref_device);
    let expected = support::capture_graph(&mut ref_renderer, &scene, WIDTH, HEIGHT);
    drop(ref_renderer);
    drop(ref_device);

    let device = device_for_mode(false, "atomic-swap-run");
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
        let device = device_for_mode(false, "cold-fresh");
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
        let device = device_for_mode(false, "cold-record");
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
        let device = device_for_mode(false, "cold-updated");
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
#[test]
fn first_screen_records_build_glass_interior_ahead() {
    let _lock = support::gpu_test_lock();
    let _folds = GlassFolds::set(true);
    let clock = cranpose_render_wgpu::pipeline_disk_cache::FirstScreenClock::install();
    let earlier_device = device_for_mode(false, "glass-interior-earlier");
    let mut earlier = support::LockedRenderer::on_device(&earlier_device);
    let mut children = support::striped_page(WIDTH, HEIGHT);
    children.push(large_flat_glass_pane());
    let page = support::page_graph(WIDTH, HEIGHT, children);
    let expected = support::capture_graph(&mut earlier, &page, WIDTH, HEIGHT);
    clock.advance(Duration::from_secs(3));
    let records = earlier
        .first_screen_pipelines()
        .expect("first screen records after 2s window");
    drop(earlier);
    drop(earlier_device);
    let needle = b"effect/liquid-glass-interior";
    assert!(
        records.windows(needle.len()).any(|window| window == needle),
        "test scene must exercise and record effect/liquid-glass-interior"
    );

    let later_device = device_for_mode(false, "glass-interior-later");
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
        "first-screen records must build liquid-glass-interior and backdrop pipelines ahead"
    );
    assert_eq!(frame.pixels, expected.pixels);
}
