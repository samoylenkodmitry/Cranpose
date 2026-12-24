use std::{fmt::Write as _, time::Duration};

use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_render_wgpu::{
    CompileHoldGuard, background_compiles_in_flight,
    pipeline_disk_cache::{
        QuietClock, precompiled_modules_created, retain_device_cache, runtime_modules_created,
        whole_reads,
    },
    pipelines_created, pipelines_created_off_frame,
};
use cranpose_ui_graphics::{
    Color, GraphicsLayer, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader,
    request_shader_warm_ups,
};

use crate::{shared_test_support, support};

const WIDTH: u32 = 32;
const HEIGHT: u32 = 24;
const BOUNDS: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: WIDTH as f32,
    height: HEIGHT as f32,
};

fn unique_shader(tag: &str) -> RuntimeShader {
    RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // shared-device-test:{tag}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(0.2, 0.6, 0.9, 1.0);
         }}"
    ))
}

fn shader_scene(shader: RuntimeShader) -> LayerNode {
    shader_grid([shader])
}

fn total_modules() -> u64 {
    runtime_modules_created() + precompiled_modules_created()
}

fn request_device(label: &str) -> Result<support::device::HeadlessDevice, String> {
    support::device::HeadlessDevice::request(wgpu::Backends::all(), wgpu::Limits::default(), label)
}

#[test]
fn two_hosts_sharing_device_compile_each_runtime_shader_module_and_pipeline_once() {
    let _guard = support::gpu_test_lock();
    let Ok(device) = request_device("shared-device-primary") else {
        return;
    };
    let _pin = retain_device_cache(device.device(), || {});
    let empty = support::page_graph(WIDTH, HEIGHT, Vec::new());
    let mut host_a = support::LockedRenderer::on_device_compiling_in_background(&device);
    support::capture_graph(&mut host_a, &empty, WIDTH, HEIGHT);
    assert!(host_a.wait_for_background_pipelines(Duration::from_secs(20)));

    let custom = unique_shader("dedupe-two-hosts");
    let companion = unique_shader("dedupe-two-hosts-warm");
    let modules_before = total_modules();
    request_shader_warm_ups([custom.clone(), companion]);
    let mut host_b = support::LockedRenderer::on_device_compiling_in_background(&device);
    support::capture_graph(&mut host_a, &empty, WIDTH, HEIGHT);
    support::capture_graph(&mut host_b, &empty, WIDTH, HEIGHT);
    assert!(host_a.wait_for_background_pipelines(Duration::from_secs(20)));
    assert!(host_b.wait_for_background_pipelines(Duration::from_secs(20)));

    let scene_custom = shader_scene(custom);
    let frame_a = support::capture_graph_settled(&mut host_a, &scene_custom, WIDTH, HEIGHT);
    let modules_after_a = total_modules();
    let pipelines_after_a = pipelines_created();

    let frame_b = support::capture_graph(&mut host_b, &scene_custom, WIDTH, HEIGHT);
    assert_eq!(frame_b.pixels, frame_a.pixels);
    assert_eq!(
        total_modules(),
        modules_after_a,
        "second host on the same device must not recompile the shader module"
    );
    assert_eq!(
        pipelines_created(),
        pipelines_after_a,
        "second host on the same device must reuse the compiled runtime shader pipeline"
    );
    assert!(
        modules_after_a - modules_before <= 2,
        "expected at most one module compile per unique shader, got {}",
        modules_after_a - modules_before
    );
    assert!(
        modules_after_a > modules_before,
        "expected unique probe shader to compile at least once"
    );
    drop(host_a);
    drop(host_b);
    drop(_pin);

    let Ok(replacement) = request_device("shared-device-replacement") else {
        return;
    };
    let mut host_c = support::LockedRenderer::on_device(&replacement);
    let modules_before_replacement = total_modules();
    let frame_c = support::capture_graph(&mut host_c, &scene_custom, WIDTH, HEIGHT);
    drop(host_c);
    assert_eq!(frame_c.pixels, frame_a.pixels);
    assert!(
        total_modules() > modules_before_replacement,
        "a replacement device after loss must build its own shader module"
    );
}

fn filler_shader(index: usize) -> RuntimeShader {
    let mut body = String::new();
    for step in 0..48 {
        let k = (index * 48 + step + 1) as f32 * 0.013;
        writeln!(
            body,
            "    v = mix(v, sin(v * 1.7 + vec3<f32>({k:.4})), 0.35);"
        )
        .expect("write filler shader line");
    }
    RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         // shared-device-filler:{index}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             var v = vec3<f32>(input.uv, 0.25);
         {body}
             return vec4<f32>(v, 1.0);
         }}"
    ))
}

fn shader_grid(shaders: impl IntoIterator<Item = RuntimeShader>) -> LayerNode {
    let nodes = shaders
        .into_iter()
        .map(|shader| {
            let layer = shared_test_support::layer_node(
                BOUNDS,
                ProjectiveTransform::identity(),
                GraphicsLayer {
                    render_effect: Some(RenderEffect::runtime_shader(shader)),
                    ..Default::default()
                },
                vec![support::solid_rect(BOUNDS, Color::WHITE)],
            );
            RenderNode::Layer(Box::new(layer))
        })
        .collect();
    support::page_graph(WIDTH, HEIGHT, nodes)
}

#[test]
fn dropping_first_host_before_pipeline_finishes_reuses_compiled_module_and_releases_it() {
    let _guard = support::gpu_test_lock();
    let Ok(device) = request_device("shared-device-drop-before-build") else {
        return;
    };
    let _pin = retain_device_cache(device.device(), || {});
    let empty = support::page_graph(WIDTH, HEIGHT, Vec::new());
    let mut receiver = support::LockedRenderer::on_device_compiling_in_background(&device);
    support::capture_graph_settled(&mut receiver, &empty, WIDTH, HEIGHT);
    assert!(receiver.wait_for_background_pipelines(Duration::from_secs(20)));
    support::wait_for_background_compiler_idle();
    support::capture_graph(&mut receiver, &empty, WIDTH, HEIGHT);
    let live_before = device
        .device()
        .get_internal_counters()
        .hal
        .shader_modules
        .read();

    let fillers = shader_grid((0..8).map(filler_shader));
    let target = shader_scene(unique_shader("drop-before-pipeline-build"));
    let total_before = total_modules();

    let mut sender = support::LockedRenderer::on_device_compiling_in_background(&device);
    // Keeps sender's workers busy, so the target pipeline stays queued when
    // sender drops.
    support::capture_graph(&mut sender, &fillers, WIDTH, HEIGHT);
    support::capture_graph(&mut sender, &target, WIDTH, HEIGHT);
    drop(sender);

    let frame = support::capture_graph_settled(&mut receiver, &target, WIDTH, HEIGHT);
    assert!(receiver.wait_for_background_pipelines(Duration::from_secs(20)));
    assert_eq!(frame.pixels.len(), (WIDTH * HEIGHT * 4) as usize);

    support::capture_graph_settled(&mut receiver, &fillers, WIDTH, HEIGHT);
    assert!(receiver.wait_for_background_pipelines(Duration::from_secs(20)));
    support::wait_for_background_compiler_idle();
    support::capture_graph(&mut receiver, &empty, WIDTH, HEIGHT);
    assert_eq!(
        total_modules(),
        total_before + 9,
        "every unique shader module across filler and target layers must compile exactly once"
    );
    assert_eq!(
        device
            .device()
            .get_internal_counters()
            .hal
            .shader_modules
            .read(),
        live_before,
        "retained pending runtime shader modules must be released once pipelines settle"
    );
    drop(receiver);
}

/// A window that closes leaves the builds in its queue. The threads finish
/// what they are building, and start nothing more.
#[test]
fn a_dropped_renderer_runs_no_build_of_its_queue() {
    let mut renderer = support::headless_renderer_compiling_in_background().expect("GPU required");
    let hold = CompileHoldGuard::install();
    let page = shader_grid((100..112).map(filler_shader));
    support::capture_graph(&mut renderer, &page, WIDTH, HEIGHT);
    while hold.held_builds() == 0 {
        std::thread::yield_now();
    }
    let queued =
        |hold: &CompileHoldGuard| background_compiles_in_flight() as u64 > hold.held_builds();
    assert!(
        queued(&hold),
        "builds wait behind those that the threads hold"
    );

    let built_before = pipelines_created_off_frame();
    let begun = std::thread::scope(|scope| {
        let release = scope.spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while queued(&hold) && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
            hold.held_builds()
        });
        drop(renderer);
        release.join().expect("the hold ends")
    });
    let built = pipelines_created_off_frame() - built_before;
    assert!(built <= begun, "{built} builds ran, {begun} had begun");
}

fn ten_windows_scene() -> LayerNode {
    let blurred_card = shared_test_support::layer_node(
        Rect {
            x: 2.0,
            y: 2.0,
            width: 14.0,
            height: 10.0,
        },
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: Some(RenderEffect::blur(2.0)),
            ..Default::default()
        },
        vec![support::round_rect_fill(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 14.0,
                height: 10.0,
            },
            Color::rgba(0.9, 0.3, 0.2, 1.0),
            4.0,
            None,
        )],
    );
    let custom_layer = shared_test_support::layer_node(
        Rect {
            x: 16.0,
            y: 4.0,
            width: 14.0,
            height: 16.0,
        },
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(unique_shader("ten-windows"))),
            ..Default::default()
        },
        vec![support::solid_rect(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 14.0,
                height: 16.0,
            },
            Color::WHITE,
        )],
    );
    support::page_graph(
        WIDTH,
        HEIGHT,
        vec![
            support::solid_rect(BOUNDS, Color::rgba(0.1, 0.15, 0.2, 1.0)),
            support::round_rect_fill(
                Rect {
                    x: 4.0,
                    y: 14.0,
                    width: 10.0,
                    height: 8.0,
                },
                Color::rgba(0.2, 0.8, 0.4, 1.0),
                3.0,
                None,
            ),
            RenderNode::Layer(Box::new(blurred_card)),
            RenderNode::Layer(Box::new(custom_layer)),
        ],
    )
}

#[test]
fn ten_windows_sharing_device_reuse_all_pipelines_and_avoid_extra_cache_reads() {
    let _guard = support::gpu_test_lock();
    let _cache = support::TempCacheToggle::new("ten-windows.bin");
    let clock = QuietClock::install();
    let Ok(device) = request_device("shared-device-ten-windows") else {
        return;
    };
    let _pin = retain_device_cache(device.device(), || {});
    let scene = ten_windows_scene();

    let mut first = support::LockedRenderer::on_device_compiling_in_background(&device);
    let baseline = support::capture_graph_settled(&mut first, &scene, WIDTH, HEIGHT);
    assert!(
        first.wait_for_background_pipelines(Duration::from_secs(20)),
        "first window pipelines must settle"
    );
    support::wait_for_background_compiler_idle();
    let (revision, _) = clock.wait_until_settled_quiet_wait();
    clock.expire(revision);
    clock.wait_until_persisted(revision);
    drop(first);

    let pipelines_after_first = pipelines_created() + pipelines_created_off_frame();
    let reads_after_first = whole_reads();
    assert!(
        pipelines_after_first > 0,
        "first window must build at least one pipeline"
    );

    for index in 0..10 {
        let mut window = support::LockedRenderer::on_device_compiling_in_background(&device);
        let frame = support::capture_graph(&mut window, &scene, WIDTH, HEIGHT);
        assert!(
            window.wait_for_background_pipelines(Duration::from_secs(20)),
            "window {index} background pipelines must stay idle"
        );
        support::wait_for_background_compiler_idle();
        assert_eq!(
            frame.pixels, baseline.pixels,
            "window {index} must match the first window pixel for pixel on its first frame"
        );
        drop(window);
    }

    assert_eq!(
        pipelines_created() + pipelines_created_off_frame(),
        pipelines_after_first,
        "ten subsequent windows on the shared device must build zero additional pipelines"
    );
    assert_eq!(
        whole_reads(),
        reads_after_first,
        "ten subsequent windows on the shared device must trigger zero extra pipeline cache reads"
    );
}
