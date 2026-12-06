use std::borrow::Cow;

use crate::{
    Adapter as _, Device as _, Instance as _, InstanceDescriptor, PipelineCacheDescriptor,
    RenderPipelineDescriptor, ShaderInput, ShaderModuleDescriptor,
};

#[test]
fn metal_pipeline_cache_stays_empty_until_pipeline_build_and_recovers_if_temp_file_vanishes() {
    let instance = unsafe {
        super::Instance::init(&InstanceDescriptor {
            name: "pipeline-cache-test",
            flags: wgt::InstanceFlags::empty(),
            memory_budget_thresholds: Default::default(),
            backend_options: Default::default(),
            telemetry: None,
            display: None,
        })
    }
    .expect("Metal instance should initialize");

    let exposed = unsafe { instance.enumerate_adapters(None) }
        .into_iter()
        .next()
        .expect("Metal host should expose an adapter");
    if !exposed.features.contains(wgt::Features::PIPELINE_CACHE) {
        return;
    }

    let open = unsafe {
        exposed.adapter.open(
            wgt::Features::PIPELINE_CACHE,
            &wgt::Limits::default(),
            &wgt::MemoryHints::default(),
        )
    }
    .expect("Metal device should open");

    let cache = unsafe {
        open.device.create_pipeline_cache(&PipelineCacheDescriptor {
            label: Some("lazy-metal-cache"),
            data: None,
        })
    }
    .expect("pipeline cache should create");

    assert!(
        unsafe { open.device.pipeline_cache_get_data(&cache) }.is_none(),
        "untouched Metal pipeline cache must not allocate or serialize an empty archive"
    );

    let wgsl = r#"
        @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
        @fragment fn fs() -> @location(0) vec4<f32> {
            return vec4<f32>(1.0, 0.0, 0.0, 1.0);
        }
    "#;
    let module = naga::front::wgsl::parse_str(wgsl).expect("parse wgsl");
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .expect("validate wgsl");
    let shader = unsafe {
        open.device.create_shader_module(
            &ShaderModuleDescriptor {
                label: Some("cache-test-shader"),
                runtime_checks: wgt::ShaderRuntimeChecks::default(),
            },
            ShaderInput::Naga(crate::NagaShader {
                module: Cow::Owned(module),
                info,
                debug_source: None,
            }),
        )
    }
    .expect("create shader");
    let layout = unsafe {
        open.device
            .create_pipeline_layout(&crate::PipelineLayoutDescriptor {
                label: Some("cache-test-layout"),
                flags: crate::PipelineLayoutFlags::empty(),
                bind_group_layouts: &[],
                immediate_size: 0,
            })
    }
    .expect("create layout");
    let build_pipeline = |target_cache: &super::PipelineCache, label, format| unsafe {
        open.device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(label),
                layout: &layout,
                vertex_processor: crate::VertexProcessor::Standard {
                    vertex_buffers: &[],
                    vertex_stage: crate::ProgrammableStage {
                        module: &shader,
                        entry_point: "vs",
                        constants: &Default::default(),
                        zero_initialize_workgroup_memory: false,
                    },
                },
                primitive: wgt::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgt::MultisampleState::default(),
                fragment_stage: Some(crate::ProgrammableStage {
                    module: &shader,
                    entry_point: "fs",
                    constants: &Default::default(),
                    zero_initialize_workgroup_memory: false,
                }),
                color_targets: &[Some(wgt::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgt::ColorWrites::ALL,
                })],
                multiview_mask: None,
                cache: Some(target_cache),
            })
            .expect("create render pipeline")
    };
    let pipeline = build_pipeline(&cache, "cache-test-pipeline", wgt::TextureFormat::Bgra8Unorm);

    let first = unsafe { open.device.pipeline_cache_get_data(&cache) }
        .expect("cache should serialize after building a pipeline");
    assert!(!first.is_empty(), "serialized archive must be non-empty");

    // 1. Cold cache: unlink serialized temp file and verify clean read from the open fd.
    let cold_saved = cache
        .backing_files
        .lock()
        .saved
        .as_ref()
        .map(|backing| backing.path.clone())
        .expect("serialized cache must record a saved backing file");
    std::fs::remove_file(&cold_saved).expect("unlink cold saved file");
    let clean_cold = unsafe { open.device.pipeline_cache_get_data(&cache) }
        .expect("clean read must succeed after saved temp file eviction");
    assert_eq!(
        clean_cold, first,
        "clean read after temp eviction must match prior serialized archive"
    );

    // 2. Reloaded cache: evict the loaded source file, verify clean read, then
    // perform two successive dirty re-serializations while evicting temp files
    // before each save so `source` remains restorable for Metal's archive URL.
    let reloaded = unsafe {
        open.device.create_pipeline_cache(&PipelineCacheDescriptor {
            label: Some("reloaded-metal-cache"),
            data: Some(&first),
        })
    }
    .expect("reloaded pipeline cache should create");
    let source_path = reloaded
        .backing_files
        .lock()
        .source
        .as_ref()
        .map(|backing| backing.path.clone())
        .expect("reloaded cache must record its source backing file");
    std::fs::remove_file(&source_path).expect("unlink reloaded source file");

    let clean_reloaded = unsafe { open.device.pipeline_cache_get_data(&reloaded) }
        .expect("clean read must succeed after source file eviction");
    assert_eq!(
        clean_reloaded, first,
        "clean read of reloaded cache must match original bytes"
    );

    let second_pipeline = build_pipeline(
        &reloaded,
        "cache-test-pipeline-rgba",
        wgt::TextureFormat::Rgba8Unorm,
    );
    let second = unsafe { open.device.pipeline_cache_get_data(&reloaded) }
        .expect("first dirty re-serialization must recover after source eviction");
    assert!(
        second.len() >= first.len(),
        "archive with second pipeline ({} B) should not shrink below first ({} B)",
        second.len(),
        first.len()
    );

    let first_saved = reloaded
        .backing_files
        .lock()
        .saved
        .as_ref()
        .map(|backing| backing.path.clone())
        .expect("dirty save must record a saved backing file");
    let _ = std::fs::remove_file(&source_path);
    std::fs::remove_file(&first_saved).expect("unlink reloaded saved file");

    let clean_after_dirty = unsafe { open.device.pipeline_cache_get_data(&reloaded) }
        .expect("clean read after dirty save must serve from saved fd");
    assert_eq!(clean_after_dirty, second);

    let third_pipeline = build_pipeline(
        &reloaded,
        "cache-test-pipeline-rgba16f",
        wgt::TextureFormat::Rgba16Float,
    );
    let third = unsafe { open.device.pipeline_cache_get_data(&reloaded) }
        .expect("second dirty re-serialization must still restore original source file");
    assert!(
        third.len() >= second.len(),
        "archive with third pipeline ({} B) should not shrink below second ({} B)",
        third.len(),
        second.len()
    );

    unsafe {
        open.device.destroy_render_pipeline(third_pipeline);
        open.device.destroy_render_pipeline(second_pipeline);
        open.device.destroy_render_pipeline(pipeline);
        open.device.destroy_pipeline_layout(layout);
        open.device.destroy_shader_module(shader);
        open.device.destroy_pipeline_cache(reloaded);
        open.device.destroy_pipeline_cache(cache);
    }
}
