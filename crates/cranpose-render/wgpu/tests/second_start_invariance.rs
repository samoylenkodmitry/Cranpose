use std::{fs, path::Path, time::Duration};

use cranpose_liquid::{Glass, GlassDynamics, GlassFaceTone, LiquidColors, LiquidShape};
use cranpose_render_common::graph::{CachePolicy, LayerNode, ProjectiveTransform, RenderNode};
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

fn sampled_app_shader() -> RuntimeShader {
    let source = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
// second-start-invariance-app-shader
@fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
    let atlas_size = vec2<f32>(textureDimensions(input_texture));
    let rect = u[59u];
    let has_rect = rect.z > 0.0 && rect.w > 0.0;
    let safe_size = max(rect.zw, vec2<f32>(1.0));
    let inset = vec2<f32>(0.5) / safe_size;
    let mapped = (rect.xy + clamp(input.uv, inset, vec2<f32>(1.0) - inset) * rect.zw) / atlas_size;
    let src = textureSampleLevel(input_texture, input_sampler, select(input.uv, mapped, has_rect), 0.0);
    return vec4<f32>(clamp(src.rgb * vec3<f32>(0.82, 0.94, 0.76) + vec3<f32>(0.05), vec3<f32>(0.0), vec3<f32>(1.0)), src.a);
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
        RenderEffect::runtime_shader(sampled_app_shader()),
        Color(0.25, 0.55, 0.45, 1.0),
        "App",
    ));
    children.push(large_flat_glass_pane());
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

fn assert_settled_frame_zero(label: &str, stats: &cranpose_render_wgpu::RenderStatsSnapshot) {
    assert!(
        stats.pipelines_settled(),
        "{label}: Frame 0 must settle with zero placeholders/stand-ins: {stats:?}"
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

// On a relaunch of the same build, Frame 0 must produce identical passes and
// pixels whether zero background warm-ups finished before Frame 0 or all of
// them did, both with a driver `PIPELINE_CACHE` (`Cached`) and without one
// (`Compiled`, as on iOS Simulator Metal, Windows DX12, and native GL).
#[test]
fn second_start_is_compile_order_invariant_with_and_without_pipeline_cache() {
    let _lock = support::gpu_test_lock();
    let _folds = GlassFolds::set(true);
    let scene = multi_pipeline_scene();

    for (mode_name, with_pipeline_cache) in [("compiled", false), ("cached", true)] {
        let files = CacheFiles::new();
        let cache = files.select(&format!("second-start-{mode_name}.bin"));

        let first_device = device_for_mode(with_pipeline_cache, "second-start-first");
        if with_pipeline_cache
            && !first_device
                .device()
                .features()
                .contains(wgpu::Features::PIPELINE_CACHE)
        {
            continue;
        }
        let mut first = support::LockedRenderer::on_device_compiling_in_background(&first_device);
        let expected = support::capture_graph_settled(&mut first, &scene, WIDTH, HEIGHT);
        drop(first);
        drop(first_device);
        wait_for_cache_file(&cache);

        // Order A: hold every background worker so zero warm-ups finish before Frame 0.
        let (frame_held, stats_held, frame1_builds_held) = {
            let hold = CompileHoldGuard::install();
            let device = device_for_mode(with_pipeline_cache, "second-start-held");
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

        // Order B: wait for every background warm-up to finish before Frame 0.
        let (frame_warmed, stats_warmed, frame1_builds_warmed) = {
            let device = device_for_mode(with_pipeline_cache, "second-start-warmed");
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

        assert_settled_frame_zero(&format!("{mode_name} held"), &stats_held);
        assert_settled_frame_zero(&format!("{mode_name} warmed"), &stats_warmed);
        assert_eq!(
            stats_held.pass_count, stats_warmed.pass_count,
            "{mode_name}: Frame 0 pass count must not depend on compile completion order \
             (held={stats_held:?}, warmed={stats_warmed:?})"
        );
        assert_eq!(
            frame1_builds_held, 0,
            "{mode_name} held: Frame 1 must not build deferred Frame 0 pipelines"
        );
        assert_eq!(
            frame1_builds_warmed, 0,
            "{mode_name} warmed: Frame 1 must not build deferred Frame 0 pipelines"
        );
        support::assert_same_bytes(
            &format!("{mode_name} held vs expected"),
            WIDTH,
            &frame_held.pixels,
            &expected.pixels,
        );
        support::assert_same_bytes(
            &format!("{mode_name} warmed vs expected"),
            WIDTH,
            &frame_warmed.pixels,
            &expected.pixels,
        );
    }
}

// Fresh installs and updated builds stay `Cold`: when background compiles are
// held, Frame 0 draws stand-ins/placeholders instead of stalling synchronously.
#[test]
fn cold_and_updated_starts_still_defer_uncompiled_pipelines() {
    let _lock = support::gpu_test_lock();
    let files = CacheFiles::new();
    let cache = files.select("cold-and-updated.bin");
    let scene = multi_pipeline_scene();

    // Fresh install (no cache file) without PIPELINE_CACHE.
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

    // Record a first launch, then mutate the build key to simulate an update.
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
    let earlier_device = device_for_mode(false, "glass-interior-earlier");
    let mut earlier = support::LockedRenderer::on_device(&earlier_device);
    let mut children = support::striped_page(WIDTH, HEIGHT);
    children.push(large_flat_glass_pane());
    let page = support::page_graph(WIDTH, HEIGHT, children);
    let expected = support::capture_graph(&mut earlier, &page, WIDTH, HEIGHT);
    #[expect(
        clippy::disallowed_methods,
        reason = "test waits out real first-screen recording window"
    )]
    std::thread::sleep(Duration::from_millis(2100));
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
