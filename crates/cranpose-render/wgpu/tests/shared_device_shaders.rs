use std::time::Duration;

use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_render_wgpu::{
    pipeline_disk_cache::{
        precompiled_modules_created, retain_device_cache, runtime_modules_created,
    },
    pipelines_created,
};
use cranpose_ui_graphics::{
    Color, GraphicsLayer, LIQUID_GLASS_WGSL, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect,
    RuntimeShader, request_shader_warm_ups,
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
    let layer = shared_test_support::layer_node(
        BOUNDS,
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            ..Default::default()
        },
        vec![support::solid_rect(BOUNDS, Color::WHITE)],
    );
    support::page_graph(WIDTH, HEIGHT, vec![RenderNode::Layer(Box::new(layer))])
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
    let glass = RuntimeShader::new(LIQUID_GLASS_WGSL);
    let modules_before = total_modules();
    request_shader_warm_ups([custom.clone(), glass]);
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
