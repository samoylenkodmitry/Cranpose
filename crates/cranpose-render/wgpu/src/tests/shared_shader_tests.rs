use std::{
    borrow::Cow,
    sync::atomic::{AtomicUsize, Ordering},
};

use super::{ShaderCode, SharedShader};

static SOURCE_BUILDS: AtomicUsize = AtomicUsize::new(0);

const SHADER: &str = "
override TINT: f32 = 0.0;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index), 0.0, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return vec4<f32>(TINT, 0.0, 0.0, 1.0);
}
";

fn counted_source() -> Cow<'static, str> {
    SOURCE_BUILDS.fetch_add(1, Ordering::Relaxed);
    Cow::Borrowed(SHADER)
}

fn pipeline_from_stages(
    device: &wgpu::Device,
    shader: &SharedShader,
    stages: &super::Stages<'_>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("shared shader test"),
        layout: Some(shader.layout()),
        vertex: wgpu::VertexState {
            module: &stages.vertex,
            entry_point: Some(stages.vertex_entry.as_ref()),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &stages.fragment,
            entry_point: Some(stages.fragment_entry.as_ref()),
            targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: stages.constants,
                ..wgpu::PipelineCompilationOptions::default()
            },
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn pipeline(device: &wgpu::Device, shader: &SharedShader, tint: f64) -> wgpu::RenderPipeline {
    let constants = [("TINT", tint)];
    let module = shader.module().clone();
    let stages = super::Stages {
        vertex: module.clone(),
        vertex_entry: Cow::Borrowed("vs_main"),
        vertex_constants: &[],
        fragment: module,
        fragment_entry: Cow::Borrowed("fs_main"),
        constants: &constants,
    };
    pipeline_from_stages(device, shader, &stages)
}

#[test]
fn every_variant_and_clone_builds_from_one_parse() {
    let (_lock, device, _queue) = crate::frame_graph::upload_test_device();
    let shader = SharedShader::new(
        &device,
        device.adapter_info().backend,
        "shared shader test",
        ShaderCode::wgsl(counted_source),
        &[],
    );
    assert_eq!(
        SOURCE_BUILDS.load(Ordering::Relaxed),
        0,
        "nothing is parsed before a pipeline needs it"
    );

    let clone = shader.clone();
    let _pipelines = [
        pipeline(&device, &shader, 0.25),
        pipeline(&device, &clone, 0.75),
        pipeline(&device, &shader, 1.0),
    ];

    assert_eq!(SOURCE_BUILDS.load(Ordering::Relaxed), 1);
    assert!(shader.module() == clone.module());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn clearing_parsed_cache_drops_cached_parse_and_reparses_next_variant() {
    static FOLDED_BUILDS: AtomicUsize = AtomicUsize::new(0);
    fn counted_folded_source() -> Cow<'static, str> {
        FOLDED_BUILDS.fetch_add(1, Ordering::Relaxed);
        Cow::Borrowed(SHADER)
    }

    let (_lock, device, _queue) = crate::frame_graph::upload_test_device();
    let backend = device.adapter_info().backend;
    if backend == wgpu::Backend::Noop {
        return;
    }
    super::clear_parsed_cache();
    let before = FOLDED_BUILDS.load(Ordering::Relaxed);
    let shader = SharedShader::new(
        &device,
        backend,
        "shared shader parsed clear test",
        ShaderCode::wgsl(counted_folded_source),
        &[],
    );

    let _first = shader.stages(("vs_main", "fs_main"), &[("TINT", 0.25)]);
    let _second = shader.stages(("vs_main", "fs_main"), &[("TINT", 0.75)]);
    assert_eq!(FOLDED_BUILDS.load(Ordering::Relaxed), before + 1);
    assert!(super::has_parsed_cache());

    super::clear_parsed_cache();
    assert!(!super::has_parsed_cache());

    let third = shader.stages(("vs_main", "fs_main"), &[("TINT", 1.0)]);
    assert_eq!(FOLDED_BUILDS.load(Ordering::Relaxed), before + 2);
    let _pipeline = pipeline_from_stages(&device, &shader, &third);
    super::clear_parsed_cache();
}
