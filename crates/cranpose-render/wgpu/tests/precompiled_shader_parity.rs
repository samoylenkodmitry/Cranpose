use cranpose_render_common::graph::{LayerNode, ProjectiveTransform, RenderNode};
use cranpose_shader_precompile::{PrecompileTarget, RuntimeShaderBundle};
use cranpose_ui_graphics::{
    Color, GraphicsLayer, RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader,
};

use crate::{shared_test_support, support};

fn parity_scene(shader: RuntimeShader, width: u32, height: u32) -> LayerNode {
    let rect = Rect {
        x: 0.0,
        y: 0.0,
        width: width as f32,
        height: height as f32,
    };
    let child = shared_test_support::layer_node(
        rect,
        ProjectiveTransform::identity(),
        GraphicsLayer {
            render_effect: Some(RenderEffect::runtime_shader(shader)),
            ..Default::default()
        },
        vec![support::solid_rect(
            rect,
            Color::from_rgba_u8(24, 60, 140, 255),
        )],
    );
    support::page_graph(width, height, vec![RenderNode::Layer(Box::new(child))])
}

#[test]
fn precompiled_metallib_and_spirv_render_identical_pixels_to_wgsl() {
    let (width, height) = (40_u32, 28_u32);
    let mut renderer = support::headless_renderer().expect("GPU required for shader parity test");
    let Some(device) = renderer.try_device() else {
        return;
    };
    if !device
        .features()
        .contains(wgpu::Features::PASSTHROUGH_SHADERS)
    {
        return;
    }
    let target = if cfg!(target_os = "macos") {
        PrecompileTarget::MacOsMetal
    } else {
        PrecompileTarget::VulkanSpirV
    };
    let wgsl_a = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         fn helper(v: f32) -> f32 {{ return clamp(v * 0.6 + 0.2, 0.0, 1.0); }}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let s = textureSample(input_texture, input_sampler, input.uv);\n\
             return vec4<f32>(helper(input.uv.x) * u[0].x, s.g, s.b, 1.0);\n\
         }}\n"
    );
    let wgsl_b = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         fn helper(v: f32) -> f32 {{ return clamp(v * 0.4 + 0.3, 0.0, 1.0); }}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let s = textureSample(input_texture, input_sampler, input.uv);\n\
             return vec4<f32>(s.r, helper(input.uv.y) * u[0].x, s.b, 1.0);\n\
         }}\n"
    );
    let tmp = std::env::temp_dir().join(format!(
        "cranpose_precompiled_parity_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    let mut bundle = RuntimeShaderBundle::new("parity_test").with_target(target);
    bundle.add("a", &wgsl_a).add("b", &wgsl_b);
    let compiled = bundle.compile_in_memory(&tmp).expect("precompile bundle");
    let _ = std::fs::remove_dir_all(&tmp);
    assert_eq!(compiled.len(), 2);

    for (wgsl, (_, hash, pre)) in [
        (&wgsl_a, compiled[0].clone()),
        (&wgsl_b, compiled[1].clone()),
    ] {
        let mut wgsl_shader = RuntimeShader::new(wgsl);
        wgsl_shader.set_float(0, 0.75);
        let wgsl_frame = support::capture_graph(
            &mut renderer,
            &parity_scene(wgsl_shader, width, height),
            width,
            height,
        );

        let mut pre_renderer = support::LockedRenderer::beside_locked()
            .expect("second GPU renderer for precompiled parity test");
        let mut pre_shader = RuntimeShader::from_precompiled(hash, pre);
        pre_shader.set_float(0, 0.75);
        let pre_frame = support::capture_graph(
            &mut pre_renderer,
            &parity_scene(pre_shader, width, height),
            width,
            height,
        );

        assert_eq!(
            wgsl_frame.pixels, pre_frame.pixels,
            "precompiled bytecode must match runtime WGSL pixels identically"
        );
    }
}

#[test]
fn precompiled_shader_persists_into_pipeline_cache_and_reloads_cleanly() {
    use std::ffi::OsStr;

    use cranpose_core::debug_toggles::{debug_toggle_os, set_debug_toggle_os};

    let _lock = support::gpu_test_lock();
    let (width, height) = (32_u32, 24_u32);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("unix clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "cranpose_precompiled_cache_{}_{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let cache_path = dir.join("pipeline-cache.bin");

    let prev_file = debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE");
    let prev_enabled = debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE");
    set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", Some(OsStr::new("1")));
    set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", Some(cache_path.as_os_str()));

    let target = if cfg!(target_os = "macos") {
        PrecompileTarget::MacOsMetal
    } else {
        PrecompileTarget::VulkanSpirV
    };
    let wgsl = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             return vec4<f32>(input.uv.x * u[0].x, input.uv.y, 0.4, 1.0);\n\
         }}\n"
    );
    let mut bundle = RuntimeShaderBundle::new("cache_roundtrip").with_target(target);
    bundle.add("only", &wgsl);
    let compiled = bundle.compile_in_memory(&dir).expect("precompile");
    let (_, hash, pre) = compiled[0].clone();

    let first_pixels = {
        let mut renderer = support::LockedRenderer::beside_locked().expect("GPU required");
        let supports_both = renderer.try_device().is_some_and(|d| {
            d.features().contains(wgpu::Features::PIPELINE_CACHE)
                && d.features().contains(wgpu::Features::PASSTHROUGH_SHADERS)
        });
        if !supports_both {
            set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", prev_file.as_deref());
            set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", prev_enabled.as_deref());
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let mut shader = RuntimeShader::from_precompiled(hash, pre.clone());
        shader.set_float(0, 0.8);
        support::capture_graph(
            &mut renderer,
            &parity_scene(shader, width, height),
            width,
            height,
        )
        .pixels
    };

    let saved = std::fs::read(&cache_path).expect("pipeline-cache.bin persisted on drop");
    assert!(
        saved.len() > 2048,
        "expected non-empty binary pipeline cache blob, got only {} B",
        saved.len()
    );
    #[cfg(target_os = "macos")]
    assert!(
        saved.windows(4).any(|w| w == b"MTLB"),
        "expected serialized MTLBinaryArchive (MTLB) inside pipeline-cache.bin"
    );

    let second_pixels = {
        let mut renderer = support::LockedRenderer::beside_locked().expect("second GPU renderer");
        let mut shader = RuntimeShader::from_precompiled(hash, pre);
        shader.set_float(0, 0.8);
        support::capture_graph(
            &mut renderer,
            &parity_scene(shader, width, height),
            width,
            height,
        )
        .pixels
    };

    set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", prev_file.as_deref());
    set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", prev_enabled.as_deref());
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(first_pixels, second_pixels);
}

#[cfg(target_os = "macos")]
fn reference_metal_arch_and_pixels(
    width: u32,
    height: u32,
    wgsl: &str,
) -> Option<(String, Vec<u8>)> {
    use cranpose_render_wgpu::pipeline_disk_cache::metal_gpu_architecture;

    let mut ref_renderer = support::LockedRenderer::beside_locked().expect("GPU required");
    let device = ref_renderer.try_device()?;
    if !device
        .features()
        .contains(wgpu::Features::PIPELINE_CACHE | wgpu::Features::PASSTHROUGH_SHADERS)
    {
        return None;
    }
    let arch = metal_gpu_architecture(device)?;
    let mut wgsl_shader = RuntimeShader::new(wgsl);
    wgsl_shader.set_float(0, 0.9);
    let pixels = support::capture_graph(
        &mut ref_renderer,
        &parity_scene(wgsl_shader, width, height),
        width,
        height,
    )
    .pixels;
    Some((arch, pixels))
}

#[cfg(target_os = "macos")]
#[test]
fn offline_metal_binary_archive_hits_on_cold_start_without_placeholder() {
    use std::ffi::OsStr;

    use cranpose_core::debug_toggles::{debug_toggle_os, set_debug_toggle_os};
    use cranpose_render_wgpu::pipeline_disk_cache::{
        clear_prebuilt_metal_archives, prebuilt_metal_archive_stats,
        register_prebuilt_metal_archive,
    };

    let _lock = support::gpu_test_lock();
    let (width, height) = (40_u32, 28_u32);
    let wgsl = format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let s = textureSample(input_texture, input_sampler, input.uv);\n\
             return vec4<f32>(input.uv.x * u[0].x, input.uv.y * 0.5 + 0.25, s.b, 1.0);\n\
         }}\n"
    );
    let Some((gpu_arch, wgsl_pixels)) = reference_metal_arch_and_pixels(width, height, &wgsl)
    else {
        return;
    };

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("unix clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "cranpose_offline_metal_archive_{}_{stamp}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let cache_path = dir.join("cold-pipeline-cache.bin");

    let mut bundle = RuntimeShaderBundle::new("offline_native_test")
        .with_target(PrecompileTarget::MacOsMetal)
        .with_apple_gpu_archs(&[gpu_arch.as_str()]);
    bundle.add("native", &wgsl);
    let compiled = bundle
        .compile_in_memory_bundle(&dir)
        .expect("compile metallib + offline metal-tt binary archive");
    let archive_path = compiled
        .binary_archive
        .expect("metal-tt must produce a native binary archive on macOS");
    let (_, hash, pre) = compiled.shaders[0].clone();
    assert!(pre.metal_binary_archive);

    let prev_file = debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE");
    let prev_enabled = debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE");
    set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", Some(OsStr::new("1")));
    set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", Some(cache_path.as_os_str()));
    clear_prebuilt_metal_archives();
    register_prebuilt_metal_archive(archive_path, &[gpu_arch.as_str()]);

    let (cold_pixels, awaited_pipelines, stats) = {
        use cranpose_render_common::Renderer as _;

        let mut cold_renderer = support::LockedRenderer::beside_locked_compiling_in_background()
            .expect("cold background-compiling renderer");
        let mut shader = RuntimeShader::from_precompiled(hash, pre);
        shader.set_float(0, 0.9);
        let frame = support::capture_graph(
            &mut cold_renderer,
            &parity_scene(shader, width, height),
            width,
            height,
        );
        (
            frame.pixels,
            cold_renderer.awaits_pipelines(),
            prebuilt_metal_archive_stats(),
        )
    };

    clear_prebuilt_metal_archives();
    set_debug_toggle_os("CRANPOSE_PIPELINE_CACHE_FILE", prev_file.as_deref());
    set_debug_toggle_os("CRANPOSE_PIPELINE_DISK_CACHE", prev_enabled.as_deref());
    let _ = std::fs::remove_dir_all(&dir);

    assert!(
        !awaited_pipelines,
        "offline native Metal binary archive must render Frame 0 without queueing a compile"
    );
    assert!(
        stats.0 >= 1 && stats.1 == 0,
        "expected >= 1 FailOnBinaryArchiveMiss hit and 0 misses from offline archive, got {stats:?}"
    );
    assert_eq!(wgsl_pixels, cold_pixels);
}
