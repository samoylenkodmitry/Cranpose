use alloc::{borrow::ToOwned, string::ToString, vec::Vec};
use std::{collections::BTreeSet, path::PathBuf};

use objc2_foundation::NSFileManager;

use crate::{
    Adapter as _, Device as _, Instance as _, InstanceDescriptor, PipelineCacheDescriptor,
    RenderPipelineDescriptor, ShaderInput, ShaderModuleDescriptor,
};

fn archive_temp_dir() -> PathBuf {
    let fm = NSFileManager::defaultManager();
    fm.temporaryDirectory()
        .path()
        .map(|p| PathBuf::from(p.to_string()))
        .unwrap_or_else(std::env::temp_dir)
        .join("wgpu-mtl-archive")
}

fn process_archive_temp_files(kind: Option<&str>) -> BTreeSet<PathBuf> {
    let pid_tag = format!("-{}-", std::process::id());
    let prefix = match kind {
        Some(kind) => format!("wgpu-mtl-archive-{kind}{pid_tag}"),
        None => "wgpu-mtl-archive-".to_owned(),
    };
    let Ok(entries) = std::fs::read_dir(archive_temp_dir()) else {
        return BTreeSet::new();
    };
    entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with(&prefix)
                        && name.contains(&pid_tag)
                        && name.ends_with(".metallib")
                })
        })
        .collect()
}

fn evict_new_archive_files(before: &BTreeSet<PathBuf>, label: &str) {
    let current = process_archive_temp_files(None);
    let created: Vec<_> = current.difference(before).cloned().collect();
    assert!(
        !created.is_empty(),
        "expected Metal pipeline cache to create a temp backing file for {label}"
    );
    for path in created {
        std::fs::remove_file(&path).expect("unlink Metal pipeline cache temp file");
    }
}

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

    let baseline_files = process_archive_temp_files(None);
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
    assert_eq!(
        process_archive_temp_files(None),
        baseline_files,
        "untouched Metal pipeline cache must not write temporary archive files"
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
                module: std::sync::Arc::new(module),
                info: std::sync::Arc::new(info),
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

    // 1. Cold cache: unlink temp backing file via the OS temp directory and verify clean read.
    evict_new_archive_files(&baseline_files, "cold save");
    let clean_cold = unsafe { open.device.pipeline_cache_get_data(&cache) }
        .expect("clean read must succeed after saved temp file eviction");
    assert_eq!(
        clean_cold, first,
        "clean read after temp eviction must match prior serialized archive"
    );

    // 2. Reloaded cache: evict its temp source file, verify clean read, then perform two
    // successive dirty re-serializations while evicting temp files before each save.
    let before_reload = process_archive_temp_files(None);
    let reloaded = unsafe {
        open.device.create_pipeline_cache(&PipelineCacheDescriptor {
            label: Some("reloaded-metal-cache"),
            data: Some(&first),
        })
    }
    .expect("reloaded pipeline cache should create");
    evict_new_archive_files(&before_reload, "reloaded source");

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
    assert_ne!(
        second, first,
        "first dirty re-serialization must produce updated archive bytes instead of falling back"
    );

    evict_new_archive_files(&before_reload, "first dirty save and restored source");
    let clean_after_dirty = unsafe { open.device.pipeline_cache_get_data(&reloaded) }
        .expect("clean read after dirty save must serve from saved descriptor");
    assert_eq!(clean_after_dirty, second);

    let third_pipeline = build_pipeline(
        &reloaded,
        "cache-test-pipeline-rgba16f",
        wgt::TextureFormat::Rgba16Float,
    );
    let third = unsafe { open.device.pipeline_cache_get_data(&reloaded) }
        .expect("second dirty re-serialization must restore original source file");
    assert_ne!(
        third, second,
        "second dirty re-serialization must produce updated archive bytes instead of falling back"
    );
    assert_ne!(third, first);

    // 3. Reload the final archive and confirm all three pipelines hit without marking it dirty.
    let verified = unsafe {
        open.device.create_pipeline_cache(&PipelineCacheDescriptor {
            label: Some("verified-metal-cache"),
            data: Some(&third),
        })
    }
    .expect("verified pipeline cache should create");
    let saves_before_hits = process_archive_temp_files(Some("save"));
    let hit_bgra = build_pipeline(&verified, "verify-bgra", wgt::TextureFormat::Bgra8Unorm);
    let hit_rgba = build_pipeline(&verified, "verify-rgba", wgt::TextureFormat::Rgba8Unorm);
    let hit_f16 = build_pipeline(&verified, "verify-f16", wgt::TextureFormat::Rgba16Float);
    let verified_bytes = unsafe { open.device.pipeline_cache_get_data(&verified) }
        .expect("verified cache should return archive bytes");
    assert_eq!(
        verified_bytes, third,
        "all three pipelines must come from the re-serialized archive without rewriting it"
    );
    assert_eq!(
        process_archive_temp_files(Some("save")),
        saves_before_hits,
        "cache hits for all three pipelines must not trigger a dirty re-serialization"
    );

    unsafe {
        open.device.destroy_render_pipeline(hit_f16);
        open.device.destroy_render_pipeline(hit_rgba);
        open.device.destroy_render_pipeline(hit_bgra);
        open.device.destroy_render_pipeline(third_pipeline);
        open.device.destroy_render_pipeline(second_pipeline);
        open.device.destroy_render_pipeline(pipeline);
        open.device.destroy_pipeline_layout(layout);
        open.device.destroy_shader_module(shader);
        open.device.destroy_pipeline_cache(verified);
        open.device.destroy_pipeline_cache(reloaded);
        open.device.destroy_pipeline_cache(cache);
    }
}
